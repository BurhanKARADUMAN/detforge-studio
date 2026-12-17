# Laboratuvar Liste-Modu & Digitizer Köprüsü (`df-daq::bridge` + `df-server`, HW.1)

> Çalışan örnek: `cargo run -p df-daq --example hw_digitizer_bridge`
> Sunucu uç noktaları: `POST /api/daq/bridge/ingest`, `POST /api/daq/bridge/pipeline`, `GET /api/daq/bridge/stream`, `POST /api/daq/bridge/stream/clear`
> İlgili modüller: `crates/df-daq/src/bridge.rs`, `crates/df-server/src/bridge_api.rs`, `df-neutron::psd`, `df-spectro`

Bu kılavuz, laboratuvar sayısallaştırıcılarından (**CAEN**, **PSI DRS4**, **Red Pitaya**) ve açık veri setlerinden (**DATA.2**) gelen ham dalga formu veya liste-modu kayıtlarının DetForge Studio içine standartlaştırılmış bir akış tamponu üzerinden alınmasını ve doğrudan **`df-neutron` (PSD)** ile **`df-spectro` (spektroskopi / pik bulma / izotop tanıma / Currie MDA)** boru hatlarına bağlanmasını açıklar.

Tüm genel giriş noktaları (`df-daq::bridge` ve `df-server::bridge_api`) **paniksizdir**: bozuk/eksik ikili paketler, sonlu olmayan (`NaN`/`Inf`) değerler veya sınır dışı parametreler `DqError` / HTTP `400` veya `422` ile reddedilir.

---

## 1. Standart Liste-Modu Veri Biçimi (`ListModeEvent`)

DetForge liste-modu kaydı, CAEN DPP-PSD ve klasik nükleer yük-karşılaştırma (charge-comparison) konvansiyonunu izler:

| Alan | Tip | Açıklama |
|---|---|---|
| `event_id` | `u64` | Olay kimliği veya sayısallaştırıcı tetik sayacı |
| `t_ns` | `f64` | Olay zaman damgası [ns] (sonlu olmalı) |
| `q_short` | `f64` | Kısa kapı (prompt) yük integrali (`≥ 0`, sonlu) |
| `q_long` | `f64` | Uzun kapı (toplam) yük integrali — enerji vekili (`≥ 0`, sonlu) |
| `ch` | `u16` | Sayısallaştırıcı kanal numarası |

Türetilen nicelikler:
- Kuyruk yükü: `Q_tail = max(0, q_long - q_short)`
- PSD oranı: `PSD = Q_tail / Q_total = (q_long - q_short) / q_long` (`[0, 1]` aralığına sınırlandırılmış; `q_long ≤ 0` ise `0.0`).

### 1.1 Metin (CSV) ve İkili (`DFLM` v1) Biçimler

- **CSV (`parse_list_mode_csv` / `format_list_mode_csv`):**
  - Kanonik başlık: `event_id,t_ns,q_short,q_long,ch`
  - Virgül (`,`), noktalı virgül (`;`) veya sekme (`\t`) ayırıcılarını, `#` yorum satırlarını, başlık sırası değişikliklerini ve CAEN CoMPASS takma adlarını (`TIMETAG`, `ENERGYSHORT`, `ENERGY`, `CHANNEL`) kabul eder.
- **İkili `DFLM` v1 (`parse_list_mode_binary` / `encode_list_mode_binary`):**
  - 16 baytlık little-endian başlık: sihirli baytlar `"DFLM"`, sürüm `u16 = 1`, bayraklar `u16 = 0`, kayıt sayısı `u32`, ayrılmış `u32 = 0`.
  - Her olay sabit **34 bayt** (LE): `event_id: u64`, `t_ns: f64`, `q_short: f64`, `q_long: f64`, `ch: u16`.

---

## 2. Desteklenen Digitizer İçe Aktarıcıları

| Format (`format`) | Donanım / Veri Kaynağı | Ayrıntılar |
|---|---|---|
| `caen_binary` | CAEN WaveDump `.dat` (DT5720 / DT5730 / DT5751 / V1730) | Her olay 24 baytlık LE başlık (`6 × u32`: `event_size`, `board_id`, `pattern`, `channel`, `event_counter`, `trigger_time_tag`) + `u16` LE ADC kodları. `CaenBinaryConfig { f_s_hz, n_bits, fsr_v, tick_ns, invert_polarity }`. |
| `caen_csv` | CAEN WaveDump ASCII veya CoMPASS dalga formu CSV | `Record Length:` çoklu olay metin dökümleri ve `BOARD;CHANNEL;TIMETAG;ENERGY;ENERGYSHORT;FLAGS;SAMPLES...` satırları. |
| `drs4_binary` | PSI DRS4 Evaluation Board `.dat` (DRSOsc v5) | `DRS2` + `TIME` (kanal başına 1024 × `f32` LE hücre genişliği `dt_ns`) + `EHDR` olay başlıkları (`B#`, `T#`, `C001`–`C004`, 4 bayt scaler + 1024 × `u16` LE). |
| `red_pitaya_csv` | Red Pitaya STEMlab 125-14 CSV | `time,in1[,in2]` veya tek sütun voltaj; `t_s` / `t_ms` / `t_us` / `t_ns` başlıklarından otomatik zaman birimi ve `# decimation=...` desteği. |
| `red_pitaya_binary` | Red Pitaya ham DMA/AXI `i16` LE tamponu | 14-bit işaretli `i16` LE tek veya 2 kanallı ardışık (interleaved) örnekler (`fsr_v = 2.0 V` LV veya `40.0 V` HV jumper). |
| `data2_csv` | DATA.2 Zenodo PSD dalga formu CSV'leri | `label,pulse_idx,s0,s1,...` biçimi: Zenodo 7754573 (EJ299-33, 280 örnek @ 1 GSPS) ve Zenodo 14305929 (NE213A, 1001 örnek @ 1 GSPS). |
| `list_mode_csv` / `list_mode_binary` | Standart DetForge liste-modu | Doğrudan `ListModeEvent` girişi. |

### Dalga Formundan Liste-Modu Çıkarımı (`WaveformExtractConfig`)

Her ham dalga formu (`WaveformRecord`), `extract_list_mode_event` ile standart `ListModeEvent`'e dönüştürülür:
1. İlk `baseline_samples` örneğin ortalamasıyla DC taban çıkarma.
2. `auto_invert_negative: true` iken baskın negatif darbelerin (PMT / eviren TIA) polarite çevrimi.
3. Tepe örneği `p` etrafında yamuk (trapezoidal) `|v|` integrali:
   - `m0 = p - pre_peak_samples`
   - `m1 = p + short_gate_samples`
   - `m2 = p + long_gate_samples + 1`
   - `q_short = trapz(|v[m0..=m1]|)`, `q_long = trapz(|v[m0..m2]|)`.
   - Toplamsallık gereği `q_long - q_short = trapz(|v[m1..m2]|)` olduğundan `psd_ratio()` sonucu `df_neutron::psd::charge_comparison_window` ile sayısal olarak birebir özdeştir.
4. `refine_time_dcfd: true` iken `df_daq::dsp::dcfd_triggers` ile alt-örnek tetik zamanı `t_ns`'e eklenir.

---

## 3. Sınırlı Akış Tamponu (`EventStreamBuffer`)

Sürekli laboratuvar veri akışlarında bellek taşmasını önlemek için `EventStreamBuffer` sabit kapasiteli `VecDeque<ListModeEvent>` kullanır (`1..=1 000 000`, sunucu API tavanı `100 000` olay/akış ve en fazla `16` eşzamanlı adlandırılmış akış):

- **`OverflowPolicy::DropOldest` (`drop_oldest`):** Halka tampon — yeni olay geldiğinde en eski olay düşürülür ve `total_dropped` artırılır.
- **`OverflowPolicy::RejectNew` (`reject_new`):** Geri basınç — tampon doluyken gelen yeni olay reddedilir.
- **Zaman sıralama & telemetri:** Çok kanallı sayısallaştırıcılardan sırasız gelen paketler `snapshot(sort_by_time: true)` / `drain(..., true)` ile `(t_ns, event_id)` sırasına konur; `stats()` kanal bazlı sayımları, `[t_min_ns, t_max_ns]` aralığını ve tahmini olay hızını (`estimated_rate_hz`) raporlar.

---

## 4. `df-server` API Sözleşmesi ve Boru Hattı Bağlantısı

### Uç Noktalar

| Yöntem & Yol | İşlev |
|---|---|
| `POST /api/daq/bridge/ingest` | CSV (`payload_text`), ikili (`payload_base64`) veya `json_events` yükünü ayrıştırır, adlandırılmış `stream_id` tamponuna yazar ve isteğe bağlı olarak `df-neutron` (PSD) + `df-spectro` aşamalarını anında koşar. |
| `POST /api/daq/bridge/pipeline` | Sunucu tamponundaki bir akış (veya satır içi `events`) üzerinde kanal süzgeci (`channel_filter`), isteğe bağlı boşaltma (`drain: true`), `df-neutron` PSD ve `df-spectro` boru hattını çalıştırır. |
| `GET /api/daq/bridge/stream` | Aktif tüm akış tamponlarının canlı istatistiklerini döndürür. |
| `POST /api/daq/bridge/stream/clear` | Verilen `stream_id` akış tamponunu temizler. |

### Doğrudan `df-neutron` (PSD) Bağlantısı

- **Sınıflandırma:** Etiketli veri (ör. DATA.2 `neutron`/`gamma`) varsa etiket bazlı (`threshold_mode = "labeled"`), kullanıcı `psd_threshold` verdiyse manuel (`"manual"`), aksi hâlde 1B PSD oranı üzerinde otomatik Otsu çift-tepe eşiği (`"auto_otsu"`) kullanılır.
- **Motor çağrıları:** `df_neutron::psd::separation_fom` ile `FoM = |μ_n − μ_g| / (FWHM_n + FWHM_g)`, 2B PSD yoğunluk haritası (`histogram_2d`) ve 1B projeksiyon (`projection_1d`) üretilir. Ham dalga formları aynı istekte geldiyse `baseline_subtract`, `charge_comparison_window` ve `cfd_zero_crossing_time` çapraz doğrulaması (`waveform_crosscheck`) eklenir.

### Doğrudan `df-spectro` Bağlantısı

- **Parçacık kapısı (`spectro_gate`):** `"all"`, `"gamma"` (nötron bandını dışlayarak temiz gama spektroskopisi) veya `"neutron"`.
- **Kalibrasyon:** 3+ ayrık kalibrasyon noktası (`calibration_points`) verilirse tekillik denetimli `df_spectro::calibrate::fit_energy_calibration` (kuadratik `E = a·x² + b·x + c`), aksi hâlde doğrusal `energy_scale_kev * q_long + energy_offset_kev` uygulanır.
- **Pik bulma & izotop tanıma:** `df_spectro::smooth::find_peaks` (Savitzky-Golay 2. türev / Mariscotti) + `estimate_fwhm`, ardından `df_spectro::library::identify` (11 izotopluk Bayesçi posterior) + `false_alarm`.
- **Currie limitleri:** Her tespit edilen pik için `df_spectro::mda::currie_lc`, `currie_ld` ve verim/canlı-süre/dallanma oranı verildiyse `currie_mda` (Bq) hesaplanır.

### Kodda Zorlanan Sınırlar

- Bozuk JSON → HTTP `400`; sınır dışı alan, geçersiz base64, tekil kalibrasyon matrisi veya güvenli olmayan `stream_id` → HTTP `422`; bulunmayan akış → HTTP `404`.
- Tek istekte en fazla `100 000` olay, dalga formu başına en fazla `131 072` örnek, PSD 2B ızgarası `4..=128`, spektroskopi histogramı `16..=4096` kanal.

---

## 5. Çalışan Örnek ve Doğrulama Testleri

- **Örnek uygulama:**
  ```bash
  cargo run -p df-daq --example hw_digitizer_bridge
  ```
- **Uçtan uca testler:**
  - `crates/df-daq/tests/hw_bridge_e2e.rs` — Liste-modu CSV/`DFLM`, CAEN binary/ASCII, DRS4 `DRS2` binary, Red Pitaya CSV/`i16` binary, `EventStreamBuffer` taşma/sıralama/hız ve DATA.2 gerçek dalga formları.
  - `crates/df-server/tests/bridge_api.rs` — Sentetik CAEN/DRS4/Red Pitaya + iki aşamalı akış tamponunda gama-kapılı Cs-137/Co-60 spektroskopi & Bayesçi izotop tanıma + gerçek DATA.2 (Zenodo 7754573 EJ299-33 ve Zenodo 14305929 NE213A) HTTP boru hattı testleri + düşmanca girdi reddi.

---

## 6. Bilinen Sınırlar

- **Canlı donanım USB/Ethernet sürücüsü yok:** `df-daq::bridge` çevrim dışı/akışlı dosya ve paket (HTTP/belge/ikili tampon) katmanını sağlar; CAEN CAENDigitizer SDK, DRS4 USB libusb veya Red Pitaya SCPI TCP soketi doğrudan gömülü değildir (bağımlılık ekleme yasağı ve platform taşınabilirliği gereği).
- **Gerçek CAEN / DRS4 / Red Pitaya donanım ölçümü:** Bu cihazlardan alınmış ham laboratuvar kayıtlarıyla donanım doğrulaması **ÖLÇÜLMEDİ** (sentetik biçim uyumluluğu test edilmiştir; gerçek deneysel dalga formu doğrulaması CC-BY-4.0 DATA.2 Zenodo 7754573 ve 14305929 setleriyle yapılmıştır).
- **DRS4 zaman kalibrasyonu:** `parse_drs4_binary` `TIME` bloğundaki 1024 hücrenin ortalama `dt_ns` değerinden etkin `f_s_hz` hesaplar; hücre-bazlı doğrusal olmayan zaman düzeltmesi (trigger-cell dönümlü interpolasyon) henüz uygulanmaz.
- **Otomatik Otsu eşiği:** Etiketsiz akışlarda tek modlu (yalnız gama veya yalnız nötron) bir veri setine otomatik Otsu uygulandığında yapay bir bölme noktası üretir; tek tip kaynakta `psd_threshold` veya `spectro_gate: "all"` tercih edilmelidir.
