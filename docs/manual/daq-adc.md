# DAQ / ADC Sayısallaştırıcı Çekirdeği (`df-daq`)

`df-daq` crate'i, radyasyon dedektörü ön-uç elektroniğinden (ör. TIA / şekillendirici) gelen analog
dalga biçimlerini sayısallaştıran genel bir **ADC (Analog-Sayısal Dönüştürücü)** davranışsal
modelini ve analitik SNR/SINAD/ENOB doğrulama metriklerini sağlar.

Tüm genel giriş noktaları **paniksizdir**: geçersiz yapılandırmalar `DqError` (`Result`) ile
raporlanır, sonlu olmayan (`NaN`/`Inf`) veya taşan girdiler panik üretmeden güvenli sınırlarla
işlenir.

---

## 1. Yapılandırma ve Girdi Sınırları (`AdcConfig`)

| Parametre | Alan | İzin verilen aralık (kodda doğrulanır) | Açıklama |
|---|---|---|---|
| Örnekleme hızı | `f_s_hz` | `10 MSPS .. 5 GSPS` (`1e7 .. 5e9` Hz) | `F_S_MIN_HZ .. F_S_MAX_HZ` |
| Bit derinliği | `n_bits` | `8 ..= 16` bit | `N_BITS_MIN ..= N_BITS_MAX` |
| Tam ölçek aralığı | `fsr_v` | `> 0`, sonlu (V) | Negatif ve pozitif ray arası toplam aralık |
| Giriş ofseti | `input_offset_v` | sonlu (V) | Kuantizasyon öncesi `v_in + input_offset_v` olarak eklenir; bipolar `[-FSR/2, +FSR/2]` sinyali için `fsr_v / 2` |
| Termal gürültü | `thermal_noise_rms_v` | `>= 0`, sonlu (V RMS) | Giriş-referanslı analog ön-uç Gauss gürültüsü |
| Saat seğirmesi | `aperture_jitter_s` | `>= 0`, sonlu (s RMS) | Örnekleme anı Gauss zaman hatası $t_j$ |
| Anti-aliasing kesim | `anti_alias_cutoff_hz` | `None` veya `> 0`, sonlu (Hz) | Tek kutuplu RC analog ön-filtre $-3\;\text{dB}$ kesim frekansı |
| INL katsayıları | `inl_coeffs` | tüm öğeler sonlu | Normalleştirilmiş girişte $(2u - 1)^{k+2}$ polinom bükülmesi |
| DNL bağıl RMS | `dnl_relative_rms` | `>= 0`, sonlu (LSB RMS) | Statik kod-genişliği bozulması |

---

## 2. Fizik ve Analitik Formüller

1. **LSB adım genişliği:**
   $$\Delta = \frac{\mathrm{FSR}}{2^N}$$

2. **İdeal tam ölçek sinüs kuantizasyon SNR'ı (`ideal_snr_db`):**
   $$\mathrm{SNR}_{\text{ideal}} = 6.02\,N + 1.76\;\text{dB}$$

3. **Saat seğirmesi (aperture jitter) kaynaklı analitik SNR (`analytic_jitter_snr_db`):**
   $$\mathrm{SNR}_{\text{jitter}}(f_{\text{in}}, t_j) = -20 \log_{10}\!\left(2\pi f_{\text{in}} t_j\right)$$

4. **Birleşik analitik SNR (`AdcConfig::analytic_snr_db`, `AdcSimulator::theory_snr_db_at`):**
   Tam ölçek sinüs gücü $P_{\text{sig}} = \mathrm{FSR}^2 / 8$ için:
   $$P_{\text{gürültü}} = \frac{\Delta^2}{12} + \sigma_{\text{termal}}^2 + P_{\text{sig}}\,(2\pi f_{\text{in}} t_j)^2, \qquad \mathrm{SNR}_{\text{toplam}} = 10 \log_{10}\!\left(\frac{P_{\text{sig}}}{P_{\text{gürültü}}}\right)$$

5. **Etkin bit sayısı (`enob_from_sinad`, `AdcConfig::analytic_enob`):**
   $$\mathrm{ENOB} = \frac{\mathrm{SINAD}_{\text{dB}} - 1.76}{6.02}$$

6. **Ölçülen SINAD (`AdcSimulator::measured_sinad_db_at`):**
   Kayıt üzerine 3-parametreli en küçük kareler temel sinüs fit'i ($a_0 + a_1 \cos\omega k + a_2 \sin\omega k$)
   uygulanır; temel bileşen gücü artık (kuantizasyon + termal + jitter + harmonik distorsiyon + kırpma)
   gücüne bölünerek $10\log_{10}(P_{\text{sinyal}} / P_{\text{artık}})$ hesaplanır.

7. **Tek kutuplu analog anti-aliasing ön-filtre (`apply_anti_alias_filter`, `anti_alias_gain_db`):**
   Geri Euler ayrıklaştırması $y[n] = y[n-1] + \alpha (x[n] - y[n-1])$, $\alpha = \Delta t / (\Delta t + \frac{1}{2\pi f_c})$
   ve analitik genlik yanıtı $|H(f)|_{\text{dB}} = -10\log_{10}(1 + (f/f_c)^2)$.

---

## 3. Simülasyon Zinciri (`AdcSimulator`)

- **`run(&self, x, tone_hz, rng)`**: `f_s` hızında önceden örneklenmiş bir gerilim dizisini işler:
  1. Tek kutuplu anti-aliasing ön-filtre (etkinse),
  2. Saat seğirmesi: 4-noktalı kübik Lagrange interpolasyonu (kayıt kenarlarında lineer yedekli),
  3. Analog ön-uç termal gürültüsü $\mathcal{N}(0, \sigma_{\text{termal}})$,
  4. Statik INL polinom bükülmesi + deterministik statik DNL geçiş-eşiği tablosu,
  5. Ray kırpma (`[0, FSR)`) ve `[0, 2^N - 1]` kod üretimi,
  6. Metrikler (`Metrics`: `ideal_snr_db`, `theory_snr_db`, `measured_sinad_db`, `measured_enob`, `residual_rms_v`, `measured_dnl_lsb_rms`, `clipped_fraction`).
- **`run_sampled_fn(&self, n_samples, tone_hz, signal_fn, rng)`**: Sürekli zamanlı bir $v(t)$
  fonksiyonunu doğrudan $t_n = n/f_s + \Delta t_n$ anlarında örnekler; özellikle Nyquist'e yakın
  yüksek frekanslarda ayrık interpolasyon sapması olmadan analitik jitter SNR doğrulaması sağlar.

---

## 4. Çalıştırılabilir Örnek, Testler ve Benchmark Durumu (`u1`)

```bash
cargo test -p df-daq -q
cargo run -p df-daq --example adc_digitizer_demo
```

- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.

---

## 5. Bilinen Sınırlar ve Modellenmeyen Etkiler

| Etki / Kapsam | Durum | Not |
|---|---|---|
| Yüksek dereceli anti-aliasing filtre (Butterworth/Chebyshev/Bessel) | YOK | Yalnız tek kutuplu (1. derece RC) alçak geçiren filtre uygulanır |
| Sürekli zamanlı Nyquist üstü aliasing (katlama) | Kısmi | `run_sampled_fn` ile $f_{\text{in}} > f_s/2$ katlanır; ayrık `run(x)` girişindeki dizi zaten $f_s$'de örneklenmiştir |
| Çok kanallı interleaved ADC kazanç/ofset/faz uyumsuzluğu | YOK | Tek kanallı ADC modeli |
| 1/f (flicker) gürültü ve faz gürültüsü spektrumu | YOK | Beyaz Gauss termal gürültü ve beyaz Gauss saat seğirmesi |
| Eksik kod (missing code, $\mathrm{DNL} = -1$) ve monotonik olmayan transfer | Kısmi | DNL kod genişlikleri kararlı ikili arama için `[0.05, 5.0]` LSB aralığına kırpılır |
| Gerçek donanım / ticari ADC datasheet ölçüm doğrulaması | **ÖLÇÜLMEDİ** | Yalnız analitik kapalı formüller (`6.02N + 1.76 dB`, jitter/termal SNR) ile doğrulandı |
