# TDC ve Çok-Kanallı Tetik/Koinsidans Motoru (`df-daq::tdc`)

Müon dedektörü okumaları için zamanölçüm çekirdeği: TDC bin genişliği
(LSB 5 ps–1 ns), kod yoğunluğu DNL/INL tabloları, çoklu-vuruş ölü zamanı,
kanal-arası kayma düzeltmesi (deskew) ve donanım tarzı `M-of-N` + veto
tetik motoru. `df-coinc-engine::tdc_bridge` bu motoru `CoincConfig`
parametreleriyle bağlar.

Tüm giriş noktaları **paniksizdir**: geçersiz yapılandırma `DqError`
(`Result`) döndürür.

---

## 1. TDC Yapılandırması

`TdcConfig { bin_width_ps, n_codes, start_time_ps }`

- `bin_width_ps` **5 ps .. 1000 ps (1 ns)** aralığında doğrulanır
  (sınırlar dahil; `TDC_BIN_WIDTH_MIN_PS` / `TDC_BIN_WIDTH_MAX_PS`).
- `n_codes` halka (ring) kod sayısı: `2 .. 2^20`. Tam ölçek =
  `bin_width_ps * n_codes`.
- Eşleme (öklidematik, negatif zamanlar da halkaya sarar):
  `code = floor((t_ps - start_time_ps) / bin_width_ps) mod n_codes`.
- `code_to_time_center_ps` kodun merkez zamanını verir; gidiş-dönüş
  eşlemesi vuruşu kendi bin içinde tutar (test ile doğrulanır).

## 2. Kod Yoğunluğu DNL/INL

- `histogram_codes(cfg, times_ps)` → `n_codes` adet sayım. NaN/Inf vuruş
  zamanı hata döndürür (sessizce ele çöpe atılmaz).
- `code_density_dnl(counts)`: `DNL[i] = counts[i]/mean - 1`,
  `mean = total/n_codes`. Homojen dağılımda tüm girişler 0; hiç ateşlemeyen
  kod `DNL = -1`; ortalamanın iki katı kod `+1`.
- `code_density_inl(counts)`: kümülatif DNL (`INL[i] = Σ_{j<=i} DNL[j]`);
  tam tablo toplamı 0'a kapanır.

## 3. Çoklu-Vuruş Ölü Zamanı

- Analitik gözlenen oranlar:
  - **Non-paralizlenebilir (sabit ölü zaman):** `R_obs = R_true / (1 + R_true·τ)`
  - **Paralizlenebilir:** `R_obs = R_true · exp(-R_true·τ)`
- `apply_deadtime_nonparalyzable(times_ps, dead_time_ps)`: vuruş listesini
  süzer; `t - t_last_kept < τ` olan vuruşlar atılır. Girdi sırası korunur;
  sırasız girdide içerik aynı kalır (kararlı sıralama).
- Ölçüm doğrulaması (test): 200 kHz Poisson akışı, τ = 1 µs → ölçülen oran
  analitik değerden %2 içinde.

## 4. Kanal-Arası Kayma (Deskew)

`deskew_channels(channels_ps, offsets_ps)`: kanal `c`'nin tüm vuruş zamanları
`offsets_ps[c]` kadar kaydırılır (çıkarılır). Ofsetler **ölçülmüş** vuruş
varış kaymalarını temsil eder (kablo uzunluğu farkları vb.); birim nötrdür —
zaman birimiyle aynı olmalı. Uzunluk uyumsuzluğu ve NaN ofset reddedilir.

## 5. `M-of-N` + Veto Tetik Motoru

`CoincTriggerConfig { m_of_n, window_ns, veto_channels, veto_window_ns, per_channel_dead_time_ns }`

Tanımlı semantik (tekrar üretilebilirlik için belgelendi):

1. Her kanal kendi **non-paralizlenebilir ölü zamanından** geçer
   (`apply_deadtime_nonparalyzable`), tetikten önce.
2. Olaylar birleştirilmiş, zaman-sıralı vuruş listesinde **açgözlü**
   kümeleneir: ilk hayatta kalan vuruş çapayı (anchor) sabitler;
   `t_anchor <= t <= t_anchor + window_ns` içindeki tüm vuruşlar o olaya
   katılır (tek taraflı pencere — gerilim uzatıcı çıkışlarının örtüşmesi
   benzetimi). Her vuruş en fazla bir olaya katılır; olaylar örtüşmez.
3. Olay, vuruşlarındaki **farklı kanal sayısı** `>= m_of_n` ise kabul edilir.
4. **Veto:** kabul edilen olay, herhangi bir veto kanalının
   `[t_anchor - veto_window_ns, t_anchor + veto_window_ns]` içinde vuruşu
   varsa reddedilir (çift taraflı, sınırlar dahil).

`run_trigger` → `TriggerReport { accepted, n_input_hits, n_after_deadtime, n_rejected_m_of_n, n_rejected_veto, per_channel_counts }` (serde ile serileşir).

**Sınırlar:** Motor donanım AND-gate + monostable zincirinin *zaman
etiketi* düzeyinde davranış modelidir; sinyal şekli, darbe genişliği veya
ADC yığılması modellenmez. Veto penceresi çift taraflıdır, koinsidans
penceresi tek taraflıdır (`[t_anchor, t_anchor+window]`) — ikisi de testlarla
sabitlenmiştir.

## 6. `df-coinc-engine` Bağlantısı (`tdc_bridge`)

- `trigger_config_from_coinc(cfg, m_of_n, veto_channels, veto_window_ns, per_channel_dead_time_ns)`:
  koinsidans penceresi `CoincConfig::coincidence_window_ns`'ten gelir;
  `m_of_n`/veto/ölü zaman **çağırıcı seçimidir** (`CoincConfig` bu alanları
  taşımaz; burada uydurulmaz).
- `tdc_config_from_coinc(bin_width_ps, n_codes)`: TDC yapılandırması;
  bin genişliği sınırları `df-daq` tarafından doğrulanır.
- `run_coinc_trigger_ps(tdc, trig, channels_ps)`: ps cinsinden kanal vuruş
  listelerini ns'ye çevirip motoru koşar.

## 7. Demo ve Benchmark Durumu (`u3`, `u4`)

`cargo run -p df-daq --example tdc_muon_demo`: 3 düzlemli müon teleskobu +
veto düzlemi; TDC kod yoğunluğu, deskew, ölü zaman ve `M-of-3` + veto
sayıları deterministik tohumla yazdırılır. Tam uçtan uca zincir örneği ve UI: [`daq-dsp.md`](daq-dsp.md) (`daq_muon_trigger`).

- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
  - `u3` (dCFD/TDC vs CRLB): TDC kuantizasyon RMS bağıl hatası `%1.69` (`≤ %5`), dCFD+TDC karesel toplam bağıl hatası `%1.27` (`≤ %8`), INL kapanışı `1.79e-14` (`≤ 1e-12`).
  - `u4` (müon M-of-N + veto): 3/4 ve 4/4 verim maks `|Δ| 0.0024` (`≤ 0.02`), ilişkili veto `%100`, rastlantısal veto `|Δ| 0.00074` (`≤ 0.015`), 2/4 → 3/4 yanlış tetik baskılaması `48.5×` (`≥ 30×`), ölü-zaman bağıl hatası `5.3e-5` (`≤ %2`).
  - Gerçek FPGA/TDC donanım kaydıyla karşılaştırma **ÖLÇÜLMEDİ**.
