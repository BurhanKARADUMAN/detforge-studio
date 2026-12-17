# DAQ / FPGA DSP / TDC Boru Hattı (`df-daq`, `df-server` API & UI)

Bu kılavuz, DetForge Studio'nun analog TIA/SPICE çıktısından başlayıp
**ADC sayısallaştırma → FPGA dijital şekillendirme ve tetikleme (DSP) → TDC zamanlama ve M-of-N/veto koinsidans**
hattına kadar uzanan tam DAQ zincirini (`df-daq` crate'i, `POST /api/daq` sunucu uç noktası,
çalışma ortamı `DAQ / DSP` sekmesi ve `daq_muon_trigger` örneği) açıklar.

Alt modül ayrıntıları için ayrıca bkz.:
- `docs/manual/daq-adc.md` — ADC sayısallaştırıcı çekirdeği
- `docs/manual/daq-tdc.md` — TDC halka kodlama, DNL/INL, ölü zaman ve M-of-N/veto tetik

Tüm genel giriş noktaları (`df-daq` ve `df-server::daq_api`) **paniksizdir**:
geçersiz yapılandırma `DqError` / HTTP `400` veya `422` ile raporlanır; sonlu olmayan
(`NaN`/`Inf`) değerler reddedilir veya güvenli biçimde sınırlandırılır.

---

## 1. Uçtan Uca Zincir (Analog TIA/SPICE → ADC → FPGA DSP → TDC)

1. **Analog TIA/SPICE Girdisi:**
   - Aktif çalışmanın TIA/SPICE dalga formu (`sample_waveform.t_ns`, `sample_waveform.voltage_mv`
     veya COMSOL+SPICE `v_mv`), ADC örnekleme saatine (`dt = 1 / f_s`) doğrusal enterpolasyonla
     yeniden örneklenir. Eviren TIA (baskın negatif darbe) çıktıları `auto_invert_negative: true`
     ile otomatik olarak pozitif polariteye çevrilir ve yanıt `polarity_inverted: true` bilgisini taşır.
   - Aktif çalışma yoksa veya sentetik mod seçildiyse, `n_pulses` adet bi-üstel TIA/müon darbesi
     (`tau_rise_ns`, `tau_fall_ns`, yavaş taban sürüklenmesi `baseline_drift_mv` ve `%amp_spread_pct`
     genlik dağılımıyla) üretilir.
2. **ADC Sayısallaştırıcı (`AdcConfig`, `AdcSimulator`):**
   - `f_s ∈ [10 MSPS, 5 GSPS]`, `N ∈ 8..=16` bit, `FSR > 0`, `input_offset_v`,
     girdi-referanslı termal gürültü (`thermal_noise_rms_v`), saat seğirmesi (`aperture_jitter_s`),
     tek kutuplu analog anti-aliasing süzgeci (`anti_alias_cutoff_hz`), INL/DNL ve ray kırpması.
   - Referans analitik ifadeler: `SNR_ideal = 6.02·N + 1.76 dB`,
     `SNR_jitter = -20·log10(2π·f_in·t_j)`, `ENOB = (SINAD - 1.76) / 6.02`.
3. **FPGA DSP Şekillendirme ve Tetikleme (`df-daq::dsp`):**
   - **BLR (`baseline_restore`):** Üstel taban hattı takipçisi `B[n] = B[n-1] + g·(x[n] - B[n-1])`,
     `g = 1 - exp(-dt/tau_s)`; yavaş sürüklenmeyi bastırır, kısa darbeleri korur.
   - **Trapezoidal Filtre (Jordanov & Knoll 1994):** `TrapezoidConfig { rise_samples R, flat_top_samples F, fall_samples D }`.
     Birim DC kazançlı (`Σw = 1`) nedensel FIR:
     - Kayan nokta: `trapezoid_filter_f64(x, cfg)`
     - Sabit nokta (**bit-exact**): `trapezoid_filter_fixed(x_i32, cfg, frac_bits)` (Q`frac_bits`,
       ağırlık toplamı tam `2^frac_bits`, doyurmalı `i64` biriktirme).
     - Tepe düzlemi okuma indisi: `flat_top_index = length() - 1 + F/2`.
   - **`CR-RC^n` Şekillendirici (`cr_rc_n`):** Bir CR yüksek geçiren + `n` kaskad RC alçak geçiren
     (`p = exp(-dt/tau_s)`), DC kazancı 0.
   - **Hareketli Ortalama (`moving_average`):** `w ≥ 1` boxcar süzgeç (`w = 1` özdeşlik).
   - **Tetik Ayrıcıları:**
     - **dCFD (`dcfd_triggers`):** Eşik üzerindeki her darbe öbeğinin tepesine göre `fraction · P`
       seviyesinin doğrusal enterpolasyonlu kesim zamanı — genlikten bağımsız (**zaman yürüyüşü yok**).
     - **Leading-Edge + Histerezis (`leading_edge_trigger`):** Sabit eşik aşımı, `threshold - hysteresis`
       altında yeniden kurulum.
   - **PUR (`pileup_reject`):** Kabul edilen son olaydan en az `min_gap` örnek sonrasını geçiren ölü-zaman kapısı.
   - **Enerji / PSD:** Tepe düzlemi yük okuması (`trapezoid_flat_top` / `trapezoid_flat_top_fixed`) ve
     hızlı/yavaş şekillendirme oranı (`psd_fast_slow`).
4. **TDC ve M-of-N + Veto Tetik Motoru (`df-daq::tdc`):**
   - **TDC (`TdcConfig`):** `bin_width_ps ∈ [5, 1000]` ps, halka kod sayısı `n_codes ∈ [2, 2^20]`
     (UI API tavanı `4096`), `histogram_codes`, kod-yoğunluğu `code_density_dnl` / `code_density_inl`.
   - **Çoklu Kanal M-of-N + Veto (`CoincTriggerConfig`, `run_trigger`):** Kanal başına paralize olmayan
     ölü zaman (`apply_deadtime_nonparalyzable`), kanallar arası deskew (`deskew_channels`),
     tek yönlü `[t_anchor, t_anchor + window_ns]` kümeleme, en az `M` farklı kanal şartı ve
     çift yönlü `[t_anchor - veto_window_ns, t_anchor + veto_window_ns]` veto reddi.

---

## 2. `df-server` API Sözleşmesi (`POST /api/daq`)

`crates/df-server/src/daq_api.rs` uç noktası tüm eksik alanları `DaqRequest::default()` ile doldurur
ve sert sınırları uygular (`validate`, panik yok):

- **Girdi sınırları:**
  - `analog_t_ns` / `analog_v_mv`: boş olabilir (sentetik TIA dizisi) veya eşit uzunlukta
    `4..=32 768` sonlu, monoton azalmayan zaman örneği.
  - `f_s_mhz ∈ [10, 5000]`, `n_bits ∈ 8..=16`, `fsr_v ∈ [0.05, 20.0]`,
    `thermal_noise_rms_mv ∈ [0, 500]`, `aperture_jitter_ps ∈ [0, 5000]`.
  - `filter_kind ∈ {trapezoid, trapezoid_fixed, cr_rc_n, moving_average}`,
    `trigger_kind ∈ {dcfd, leading_edge}`, `dcfd_fraction ∈ [0.05, 0.95]`.
  - `tdc_bin_width_ps ∈ [5, 1000]`, `tdc_n_codes ∈ [2, 4096]`,
    `n_channels ∈ [1, 8]`, `m_of_n ∈ [1, n_channels]`, `hist_bins ∈ [4, 256]`.
  - Geçersiz JSON → HTTP `400`; sınır dışı / `NaN` alan → HTTP `422`.
- **Çıktı JSON alanları:**
  - `waveforms`: `{ t_ns, raw_mv, digitized_mv, filtered_mv, trigger_times_ns }` (en fazla 1024 önizleme noktası)
  - `adc`: `{ f_s_mhz, n_bits, fsr_v, lsb_mv, ideal_snr_db, theory_snr_db, analytic_fs_snr_db, analytic_fs_enob, measured_sinad_db, measured_enob, residual_rms_mv, clipped_fraction }`
  - `dsp`: `{ filter_kind, trigger_kind, blr_enabled, effective_threshold_mv, filtered_noise_rms_mv, filtered_peak_mv, fixed_point_max_diff_mv, n_triggers_raw, n_triggers_accepted, n_pur_rejected, trigger_times_ns }`
  - `energy_hist`: `{ bin_centers_mv, counts, mean_mv, std_mv, fwhm_pct, n_entries }`
  - `time_hist`: `{ bin_centers_ns, counts, mean_ns, std_ns, n_entries }`
  - `tdc`: `{ bin_width_ps, n_codes, full_scale_ns, quant_rms_ps, dcfd_sigma_ps, total_timing_rms_ps, dnl_rms_lsb }`
  - `coinc`: `{ m_of_n, n_channels, veto_enabled, n_input_hits, n_after_deadtime, n_accepted, n_rejected_m_of_n, n_rejected_veto, per_channel_counts, analytic_observed_rate_hz }`

---

## 3. Çalışma Ortamı `DAQ / DSP` Sekmesi (TR/EN)

`ui/index.html` içindeki `data-tab="daq"` sekmesi (tam TR/EN i18n eşliği):
- **Kaynak seçimi:** *TIA/Müon Darbe Dizisi* veya *SPICE Dalga Formunu Aktar* düğmesiyle aktif çalışmanın
  `sample_waveform` (TIA/SPICE) çıktısını doğrudan ADC→FPGA→TDC hattına geçirir.
- **Grafikler:**
  1. **Ham Analog vs ADC Sayısallaştırılmış vs FPGA Filtrelenmiş Dalga Formu** (kesikli turuncu = ham analog,
     mavi = ADC, yeşil = FPGA filtre, pembe dikey çizgiler = dCFD/LED tetikler) + `PNG` indirme.
  2. **Enerji / Darbe Yüksekliği Histogramı** (`energy_hist`, ortalama mV ve FWHM %).
  3. **TDC Varış Zamanı Histogramı** (`time_hist`, `σ_t` ps, kuantizasyon RMS ve DNL RMS).

---

## 4. Çalışan Örnekler

- Uçtan uca müon tetik zinciri:
  ```bash
  cargo run -p df-daq --example daq_muon_trigger
  ```
  100 MSPS / 12-bit ADC + 16 TIA/müon darbesi + BLR + kayan-nokta/Q24 sabit-nokta trapezoid karşılaştırması +
  dCFD/LED + PUR + 25 ps LSB TDC histogramı/DNL + 3-of-4 + veto koinsidans tetik raporu üretir.
- Alt modül örnekleri:
  - `cargo run -p df-daq --example adc_digitizer_demo` (ADC)
  - `cargo run -p df-daq --example dsp_trapezoid_demo` (DSP)
  - `cargo run -p df-daq --example tdc_muon_demo` (TDC)

---

## 5. Doğrulama (`u_daq_dsp_tdc`)

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (`cargo test -p df-daq --test u_daq_dsp_tdc_benchmark`)
ve yakında yayımlanacak doğrulama makalesi:

| Alt Test | Durum | Ölçülen Sonuç (Kabul Ölçütü) |
|---|---|---|
| `u1` ADC SNR/ENOB | **PASS** | İdeal SINAD maks \|Δ\| **0.183 dB** (≤ 0.5), ENOB **0.030 bit** (≤ 0.1); termal SINAD **0.058 dB** (≤ 0.6); jitter SINAD **0.057 dB** (≤ 0.8); ideal olmayan ENOB **0.0096 bit** (≤ 0.15) |
| `u2_synthetic` Trapezoid BD + FWHM | **PASS** | Sıfır BD **0.0**, analitik BD \|Δ\| **0.0**, üstel BD azaltımı **276.6×** (≥ 50×); FWHM **%1.530** vs teori **%1.534** (bağıl hata **%0.28** ≤ %6); üçgen/trapez FWHM **8.53×** (≥ 2×); Q24 sabit vs f64 bağıl hata **6.29e-9** (≤ 1e-5) |
| `u2_e54_real_waveforms` | **PASS** | `#5` `dinot_pmt_n2014` (CC-BY-4.0, CAEN DT5751 1 GSa/s, 488 BGO Cs-137 dalga formu, `bgo_cs137_real_waveforms.csv`): üçgen→trapez BD düşüşü **9.17×** (`%92.77 → %10.12`), trapez FWHM **%13.15** vs ham integral **%13.16** (`#29` niteliksel ve `#30` özet doğrulanmış olarak korunur) |
| `u3` dCFD/TDC vs CRLB | **PASS** | Gürültüsüz dCFD walk **0.0 ps** (≤ 1e-6) vs LED **1500.0 ps** (≥ 1000); dCFD/CRLB **3.01–3.13** (∈ [1, 4]); eğim modeli bağıl hata **%2.31** (≤ %20); TDC kuantizasyon RMS **%1.69** (≤ %5); karesel toplam **%1.27** (≤ %8); INL kapanışı **1.79e-14** (≤ 1e-12) |
| `u4` Müon M-of-N + Veto | **PASS** | 3/4 verim **0.9659** vs 0.9656, 4/4 **0.7140** vs 0.7164 (maks \|Δ\| **0.0024** ≤ 0.02); ilişkili veto **%100**, rastlantısal veto \|Δ\| **0.00074** (≤ 0.015); yanlış hız bağıl hatası **%3.72 / %3.74**; baskılama **48.5×** (≥ 30×); ölü-zaman bağıl hatası **5.3e-5** (≤ %2) |

---

## 6. Bilinen Sınırlar

- **ADC:** Yalnız tek kutuplu anti-aliasing süzgeci (Butterworth/Chebyshev yok); beyaz Gauss gürültü ve saat seğirmesi (1/f veya faz gürültüsü spektrumu yok); gerçek ADC donanım ölçümü **ÖLÇÜLMEDİ**.
- **DSP:** Trapezoid tepe düzlemi yük okuması yalnızca filtre penceresi darbe platosu içindeyken geçerlidir; dCFD tepe-referanslı çevrim dışı (batch) tanımdır (çift uçlu sinyalde nedensel sıfır-geçiş CFD'si değildir); `psd_fast_slow` dedektör-bağımsız şekillendirme oranı vekilidir.
- **TDC & API:** Tek bir TIA/SPICE darbesi verildiğinde enerji ve TDC varış histogramlarını anlamlı biçimde doldurmak için filtrelenmiş taban gürültüsü ve eğimden türetilen 240 olaylık bir topluluk (`ENSEMBLE_EVENTS`) sentezlenir; gerçek FPGA/TDC donanım kaydıyla karşılaştırma **ÖLÇÜLMEDİ**.
