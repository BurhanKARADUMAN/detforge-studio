# Ölçümümü Karşılaştır — `df-calib` / `df-server`

> **Durum:** `experimental` (nitel karşılaştırma akışı; yüklenen ölçüm dosyası kalibrasyon fit girdisi olarak kullanılmaz).
> **UI sekmesi:** **Kalibrasyon (EC)** (`#tab-calib`) → **Ölçümümü karşılaştır** (`#userCompareCard`).
> **HTTP API:** `POST /api/user-compare`, `POST /api/exp-compare`, `POST /api/comparison-report`.
> **English guide:** [`docs/manual/en/compare-measurement.md`](en/compare-measurement.md).
> **İlgili kılavuzlar:** [`kalibrasyon.md`](kalibrasyon.md), [`dosya-turleri.md`](dosya-turleri.md), [`belirsizlik-butcesi.md`](belirsizlik-butcesi.md).

---

## 1. Amaç ve Kapsam

**Ölçümümü karşılaştır** akışı, laboratuvarda alınan bir spektrumu (veya API üzerinden bir dalga formunu) DetForge Studio'nun arşivlenmiş bir simülasyon koşusuyla (`runs/<run_id>/events.csv`) veya gruplanmış bir simülasyon spektrumuyla aynı eksende karşılaştırmak için kullanılır. Akış şunları üretir:

- Üst üste spektrum (ölçüm vs ölçekli simülasyon) ve normalize artık (*pull*) grafiği,
- Açıkça belirtilen normalizasyon modu ve çarpanı, serbest parametre sayısı ($k$), $\chi^2 / \mathrm{ndf}$, gruplanmış Kolmogorov–Smirnov ($D, p$),
- Fotopik konumu, FWHM ve enerji çözünürlüğü farkları ($\text{sim} - \text{ölçüm}$),
- **Ayar / Sınama** SHA-256 sızıntı denetimi (`calibration/results/dataset_split_ledger.jsonl`),
- Dışa aktarılabilir **JSON** (`detforge.comparison.report/v1`) ve betiksiz, XSS-güvenli **HTML** karşılaştırma raporu.

---

## 2. Desteklenen Ölçüm Biçimleri

| Biçim | Uzantı | Okuyucu / Uç | Notlar |
|---|---|---|---|
| Spektrum CSV / TSV / metin | `.csv`, `.tsv`, `.txt`, `.dat` | `/api/user-compare`, `/api/exp-compare` | 1 sütun (`counts`), 2 sütun (`x, counts`) veya `/api/exp-compare` üzerinden 3+ sütun (`x, counts, sigma/err`). `df_calib::import::parse_csv_spectrum` düzensiz bin aralıklarını da korur; `userdata::csv_spectrum` (`/api/user-compare`) eşit aralıklı $x$ ekseni ve en az 10 satır ister. |
| Amptek PMCA | `.mca` | `/api/user-compare`, `/api/exp-compare` | `<<PMCA SPECTRUM>>`, isteğe bağlı `<<CALIBRATION>>` (`LABEL - ...` ve en az 2 `kanal değer` çifti ile doğrusal fit), `<<DATA>>` … `<<END>>`, `LIVE_TIME`. |
| NPES JSON v2 | `.json` | `/api/user-compare`, `/api/exp-compare` | `schemaVersion: "NPESv2"`, `data[0].resultData.energySpectrum` (`numberOfChannels`, `polynomialOrder` tutarlılığı doğrulanır). |
| ANSI N42.42 XML | `.n42`, `.xml` | `/api/user-compare`, `/api/exp-compare` | `<Spectrum>` + `<ChannelData>` (`compressionCode="None"` veya `"CountedZeroes"`), `<EnergyCalibration>` (`<CoefficientValues>` veya `<ChannelBoundaries>`), ISO-8601 `<LiveTimeDuration>`/`<LiveTime>`. |
| ORTEC Maestro ikili | `.chn` | `/api/user-compare` (`content_base64`), `/api/exp-compare` (`exp_base64`) | 32 baytlık little-endian başlık (tür `-1`, 20 ms canlı/gerçek süre sayacı, `u16` kanal sayısı), `u32` sayımlar ve isteğe bağlı 512 baytlık `-102` kalibrasyon sonluğu. |
| Dalga formu CSV | `.csv` | `/api/exp-compare` (`kind: "waveform"` veya zaman başlığıyla otomatik) | `t_ns` / `time [s|ms|us|ns|ps]`, genlik sütunu ve isteğe bağlı `sigma` sütunu. Zaman ekseni otomatik `ns`'ye çevrilir. |

Örnek sentetik test dosyaları depoda mevcuttur (ölçüm **değildir**): `examples/user_measurement/synthetic_cs137.csv` ve `examples/user_measurement/synthetic_cs137.mca`.

---

## 3. Adım Adım Kullanım

### 3.1. Web Arayüzü (UI)

1. **Simülasyon koşusu üretin:** Önce sol panelden projenizi seçip **Çalışmayı Hesapla** düğmesiyle bir simülasyon çalıştırın. Tamamlanan çalışma otomatik olarak `runs/<run_id>/` altına arşivlenir.
2. **Kalibrasyon (EC) sekmesini açın:** Üst sekme çubuğundan **Kalibrasyon (EC)** sekmesine geçin; üstteki **Ölçümümü karşılaştır** kartı açılır.
3. **Ölçüm dosyasını yükleyin:** **📂 Ölçüm Dosyası Yükle** düğmesiyle `.csv`, `.tsv`, `.txt`, `.dat`, `.mca`, `.json`, `.n42`, `.xml` veya `.chn` dosyanızı seçin. İkili `.chn` dosyaları tarayıcıda base64 olarak kodlanıp gönderilir.
4. **Simülasyon koşusunu seçin:** **Simülasyon Koşusu** açılır listesinden karşılaştırılacak `run_id`'yi seçin (listeyi güncellemek için **↻**).
5. **Kurulum formunu doldurun (Karşılaştırma Kapısı):**
   - İsterseniz **Kurulum** açılır listesinden *Aktif proje kurulumu* veya hazır profillerden birini seçip alanları düzenleyin.
   - **Zorunlu 4 alan:** **Kristal** (çıplak sensör için `"none"`), **Sensör**, **Gerilim [V]** (`> 0`), **Sıcaklık [°C]** (`[-273.15, 200]`).
   - **İsteğe bağlı alan:** **Elektronik** (ör. `Fast TIA`).
   - Zorunlu alanlardan biri eksik veya geçersizse **kapı kapalı** kalır; eksikler sarı uyarı şeridinde listelenir ve karşılaştırma çalıştırılmaz.
6. **Veri rolü ve Çalışma ID seçin:**
   - **Veri Rolü:** `Ayar (kalibrasyon)` veya `Sınama (doğrulama)`.
   - **Çalışma ID (`study_id`):** İsteğe bağlı çalışma etiketi (boş bırakılırsa `default`). Aynı dosya SHA-256 özeti farklı bir `study_id` altında daha önce `ayar` olarak kullanıldıysa çapraz çalışma sızıntısı yine yakalanır ve uyarıda ilgili çalışma kimliği belirtilir.
7. **Normalizasyon ve hizalama seçeneklerini ayarlayın:**
   - **Normalizasyon:** `Alan (integral)` (varsayılan), `Tepe yüksekliği`, `En küçük kareler (χ²)`, `Canlı süre oranı` veya `Ölçeksiz (1.0×)`.
   - **Fotopik hizala:** İşaretliyken simüle eksen ölçülen fotopikle çakışacak biçimde ölçeklenir (kazanç/kalibrasyon farkı `scale` çarpanında raporlanır). Mutlak konum karşılaştırması için işareti kaldırın.
8. **Karşılaştırmayı çalıştırın:** **▶ Ölçümümü Karşılaştır** düğmesine basın.
   - Üst şeritler sentetik dosya uyarısını, kapı durumunu ve ayar/sınama sızıntı denetimini gösterir.
   - Özet kartlarda $\chi^2/\mathrm{ndf}$ (+ KS $D, p$), Tepe Farkı ($\Delta\mu$ = Ölçüm − Sim; artık grafiğiyle aynı işaret kuralı; eksik kurulum alanları ve proje sıcaklığı birimi belirsizse alan boş bırakılır ve kapı kapalı kalır), FWHM Farkı ($\Delta\mathrm{FWHM}$, $\Delta R$) ve Veri Rolü / Ölçek görünür.
   - Sol grafikte üst üste spektrum (**Y: Lin** / **Y: Log** geçişli), sağ grafikte $(O - E)/\sigma$ artık (*pull*) grafiği ($\pm 1\sigma$ ve $\pm 2\sigma$ kılavuz çizgileriyle) çizilir.
9. **Raporu dışa aktarın:** Karşılaştırma tamamlandıktan sonra **⬇ Rapor JSON** (`detforge.comparison.report/v1`) veya **⬇ Rapor HTML** (kendine yeten, `<script>` içermeyen statik HTML + gömülü SVG grafikler) düğmeleriyle raporu indirin.

### 3.2. HTTP API

- **Kullanıcı ölçümü + kapı + arşivli koşu (`POST /api/user-compare`):**
  ```json
  {
    "file_name": "synthetic_cs137.csv",
    "content": "energy [keV],counts\n...",
    "setup": {
      "crystal": "LYSO 3x3x20 mm",
      "sensor": "Hamamatsu S14160-3015PS",
      "bias_v": 42.0,
      "temperature_c": 25.0,
      "electronics": "Fast TIA"
    },
    "run_id": "20261223_...",
    "normalization": "area",
    "align_photopeak": true,
    "uncertainty_mode": "auto",
    "dataset_role": "sınama",
    "study_id": "lab_run_01"
  }
  ```
  - İkili `.chn` dosyaları için `content` yerine `content_base64` gönderilir.
  - `run_id` boş bırakılırsa yalnızca kapı ve salt-okunur split denetimi yapılır; disk dosyası yazılmaz.
  - Kapı açık ve `run_id` geçerliyse disk çıktıları `calibration/reports/user/<run_id>/` altına yazılır: `report.md`, `comparison.json`, `overlay.csv`, `overlay.svg`, `residuals.svg`, `user_import.json`, `comparison_report.json`, `comparison_report.html`.

- **Gruplanmış simülasyon veya dalga formu karşılaştırması (`POST /api/exp-compare`):**
  `sim_x`, `sim_counts` ve `exp_text` / `exp_base64` alır; farklı bin genişliklerinde sayım koruyan yeniden gruplama, dalga formu karşılaştırması, isteğe bağlı `user_uncertainty`, `normalization`, `uncertainty_mode`, `dataset_role`, `study_id`, `calibration_sha256s` ve yanıt içinde `comparison_report` nesnesi döner.

- **Rapor dışa aktarma (`POST /api/comparison-report`):**
  `format: "json"` veya `format: "html"` ile, ya önceki yanıttan gelen `report` nesnesini ya da doğrudan ölçüm + `run_id` / (`sim_x`, `sim_counts`) girdilerini alarak biçimlendirilmiş JSON veya statik XSS-güvenli HTML döner.

---

## 4. Formüller

### 4.1. Eksen Kalibrasyonu ve Yeniden Gruplama

0-tabanlı kanal indeksi $\text{ch}$ için kalibre eksen:

$$x(\text{ch}) = c_0 + c_1\,\text{ch} + c_2\,\text{ch}^2 + \dots$$

Farklı kutu (bin) genişliklerine sahip gruplanmış bir simülasyon spektrumu ($[s_l, s_r]$ kenarları, $c_j$ sayımları), ölçülen spektrumun $[d_l, d_r]$ kutu kenarlarına **sayım koruyan örtüşme integrali** (`rebin_conservative`) ile aktarılır:

$$f_{i,j} = \frac{\max\big(0,\, \min(d_{r,i}, s_{r,j}) - \max(d_{l,i}, s_{l,j})\big)}{s_{r,j} - s_{l,j}}, \qquad s_i = \sum_j f_{i,j}\,c_j, \qquad \mathrm{Var}(s_i) = \sum_j f_{i,j}^2\,c_j$$

Bir kaynak kutu birden fazla hedef kutuya bölündüğünde komşu hedef kutular arasında pozitif kovaryans ($\mathrm{Cov}(s_i, s_{i'}) = \sum_j f_{i,j} f_{i',j}\,c_j > 0$) oluşur; köşegen $\chi^2$ hesabında bu kutular arası kovaryans **yok sayılır** ve raporda açık uyarı üretilir.

Olay listesi (`events.csv` → `peak_mv`) karşılaştırmasında her olay ölçeklenerek ($x_v = v \cdot \text{scale}$) ölçülen kutulara histogramlanır; bu durumda $\mathrm{Var}(s_i) = s_i$ olur ve pencere üstündeki ($x_v > w_1$) olaylar tek bir taşma (*overflow*) kutusunda toplanır.

### 4.2. Fotopik Tahmini ve Eksen Hizalama

- **Birincil yöntem (`gaussian_fit`):** Pik tahmini $\mu_0$ etrafında $[\mu_0(1-h),\, \mu_0(1+h)]$ penceresinde (varsayılan `peak_half_width` $h = 0.15$) 5-parametreli Gauss + doğrusal arka plan Levenberg–Marquardt uyumu yapılır:
  $$\mathrm{FWHM} = 2\sqrt{2\ln 2}\,\sigma \approx 2.354820045\,\sigma, \qquad R\,[\%] = 100\,\frac{\mathrm{FWHM}}{\mu}$$
- **Yedek / dalga formu yöntemi (`direct_fallback` / `direct`):** Gauss uyumu yakınsamazsa veya kutu sayısı azsa, en yüksek kutu etrafında 3-noktalı parabolik tepe ve doğrusal enterpolasyonlu yarı-maksimum (50%) geçişleriyle $\mu$ ve $\mathrm{FWHM}$ hesaplanır (`used_fallback = true` işaretlenir ve raporda uyarı üretilir). Zaman alanındaki dalga formlarında $t_{\text{peak}}$ keyfi tetikleme ötelemesine bağlı olduğundan $R = \mathrm{FWHM}/t_{\text{peak}}$ fiziksel değildir; bu nedenle dalga formu karşılaştırmalarında `resolution_pct` ve `d_resolution_pp` alanları `None` (`—`) döndürülür.
- **Hizalama (`align_photopeak = true`):**
  - Spektrumlarda çarpımsal ölçek: $\text{scale} = \mu_{\text{ölçüm}} / \mu_{\text{sim}}$ ($+1$ serbest parametre).
  - Dalga formlarında toplamsal zaman kayması: $\Delta t = t_{\text{ölçüm}} - t_{\text{sim}}$ ($t' = t_{\text{sim}} + \Delta t$, darbe genişliği esnetilmez, $+1$ serbest parametre).
- **Tepe farkları (hizalama sonrası):**
  $$\Delta\mu = \mu_{\text{sim}} - \mu_{\text{ölçüm}}, \qquad \Delta\mu\,[\%] = 100\,\frac{\Delta\mu}{\mu_{\text{ölçüm}}}, \qquad \Delta\mathrm{FWHM} = \mathrm{FWHM}_{\text{sim}} - \mathrm{FWHM}_{\text{ölçüm}}, \qquad \Delta R\,[\text{pp}] = R_{\text{sim}} - R_{\text{ölçüm}}$$

### 4.3. Normalizasyon Modları ve Serbest Parametre Sayısı

Karşılaştırma penceresi $W$ (olay listesinde varsayılan $[0.05\,\mu_m,\, 1.3\,\mu_m]$; gruplanmış spektrum/dalga formunda tüm örtüşen aralık) içinde simüle eğri $\tilde{s}_i = \text{norm} \cdot s_i$ olarak ölçeklenir:

| Mod (`normalization`) | Tanım (`norm`) | $k_{\text{norm}}$ |
|---|---|---|
| `none` | $1.0$ | $0$ |
| `area` (varsayılan) | $\frac{\sum_{i \in W} m_i (+ m_{\text{over}})}{\sum_{i \in W} s_i (+ s_{\text{over}})}$ (dalga formunda mutlak yamuk alanı) | $1$ |
| `peak` | $\frac{\max_{i \in W} |m_i|}{\max_{i \in W} |s_i|}$ | $1$ |
| `live_time` | $t_{\text{live,meas}} / t_{\text{live,sim}}$ (yalnız spektrum; dalga formunda geçersiz) | $0$ |
| `least_squares` | Etkin belirsizlik modeli altında $\chi^2(c) = \sum (m_i - c s_i)^2 / \sigma_i^2(c)$ değerini en aza indiren $c > 0$ (varyans $c$'den bağımsızsa kapalı form, $c^2 \mathrm{Var}(s_i)$ içeriyorsa tam 1B minimizasyon) | $1$ |

Toplam serbest parametre ve serbestlik derecesi:

$$k = k_{\text{norm}} + \mathbb{I}[\text{align\_photopeak}] + k_{\text{extra}}, \qquad \mathrm{ndf} = \max(0,\, N_{\text{used}} - k)$$

### 4.4. Belirsizlik Modelleri, $\chi^2 / \mathrm{ndf}$ ve Pull Artıkları

| Belirsizlik Modeli (`uncertainty_model`) | Kutu / Örnek Varyansı $\sigma_i^2$ | Geçerli Olduğu Durum |
|---|---|---|
| `counting_statistics` | $m_i + \text{norm}^2 \cdot \mathrm{Var}(s_i)$ | Spektrum (`auto` ve kullanıcı belirsizliği yok, veya `counting_statistics`) |
| `user_only` | $\sigma_{\text{user},i}^2$ | Spektrum (`user_only`) veya dalga formu (kullanıcı belirsizliği verilmişse) |
| `combined_quadrature` | $m_i + \text{norm}^2 \cdot \mathrm{Var}(s_i) + \sigma_{\text{user},i}^2$ | Spektrum (`auto` + kullanıcı belirsizliği varsa, veya `combined_quadrature`) |
| `estimated_noise` | İlk $n_{\text{bl}} = \mathrm{clamp}(\lfloor N/10 \rfloor,\, 4,\, \min(32, N))$ örneğin örneklem varyansı $s_{\text{bl}}^2$ | Dalga formu (`auto` ve kullanıcı belirsizliği yok; $N < 4$ veya $s_{\text{bl}} \le 10^{-12}$ ise paniklemeden açık hata verir; ayrıca ilk $n_{\text{bl}}$ örneğin darbe öncesi olduğunu denetler, darbe/kenar bulaşması varsa uyarı üretir) |

Etkin kutularda ($\sigma_i > 0$):

$$r_i = m_i - \tilde{s}_i, \qquad \mathrm{pull}_i = \frac{m_i - \tilde{s}_i}{\sigma_i}, \qquad \chi^2 = \sum_{\substack{i \in W \\ \sigma_i > 0}} \frac{(m_i - \tilde{s}_i)^2}{\sigma_i^2}, \qquad \frac{\chi^2}{\mathrm{ndf}} = \begin{cases} \chi^2 / \mathrm{ndf}, & \mathrm{ndf} > 0 \\ \text{tanımsız (NaN)}, & \mathrm{ndf} = 0 \end{cases}$$

Spektrum karşılaştırmalarında ayrıca her zaman saf sayım istatistiği $\chi^2_{\text{stat}}$ ve $\chi^2_{\text{stat}}/\mathrm{ndf}$ alanları da ayrı olarak raporlanır.

### 4.5. Gruplanmış Kolmogorov–Smirnov (KS) Testi (Spektrumlar)

$$D = \max_{i \in W} \left| F_m(i) - F_s(i) \right|, \qquad n_{\text{eff}} = \frac{A_m A_s}{A_m + A_s}, \qquad \lambda = \left(\sqrt{n_{\text{eff}}} + 0.12 + \frac{0.11}{\sqrt{n_{\text{eff}}}}\right) D$$

$$p = Q(\lambda) = 2 \sum_{k=1}^{100} (-1)^{k-1} e^{-2 k^2 \lambda^2} \quad (\lambda < 0.2 \text{ için } p = 1.0)$$

---

## 5. Karşılaştırma Kapısı, Sentetik Veri Etiketi ve Ayar/Sınama Ayrımı

1. **Karşılaştırma Kapısı (`df_calib::userdata::gate`):**
   - `crystal` ve `sensor` boş olamaz; `bias_v > 0` sonlu olmalı; `temperature_c ∈ [-273.15, 200.0]` sonlu olmalı; spektrumda en az 10 kanal ve toplam $> 0$ sayım bulunmalıdır.
   - Kapı kapalıysa hiçbir rapor dosyası diske yazılmaz ve tüm nedenler döndürülür; hiçbir alan tahmin edilmez.
   - Kullanıcı yüklemesi `Role::Qualitative` olarak işaretlenir; asla parametre fit'ine girmez.
2. **Sentetik Veri Etiketi:**
   - Metin içinde `"synthetic"`, `"not a measurement"`, `"ölçüm değil"` veya `"olcum degil"` (büyük/küçük harf duyarsız) geçerse `synthetic = true` olur, her raporda **`ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data`** bandı basılır ve `bağımsız sınama` etiketi **verilmez**.
3. **Ayar / Sınama SHA-256 Ayrımı (`df_calib::split`):**
   - Her başarılı karşılaştırma ve rapor hazırlığının ardından, yüklenen dosyanın ham baytlarının SHA-256 özeti `study_id` bilgisiyle birlikte `calibration/results/dataset_split_ledger.jsonl` (git-yoksayılan, yalnızca eklemeli) defterine işlenir. Rapor dosyaları önce geçici bir alt dizine yazılır ve defter kaydı (`tx.commit()`) kalıcı olarak işlendikten sonra iki aşamalı yedekleme/taşıma ile son adlarına aktarılır; dolayısıyla başarısız karşılaştırma veya yazma hatalarında deftere kayıt eklenmez, defter yazımı başarısız olursa `"bağımsız sınama"` etiketli hiçbir çıktı diskte görünür bırakılmaz, yayımlama sırasında bir yeniden adlandırma hatası oluşursa önceki çıktılar geri yüklenir (geri alma da başarısız olursa kurtarma için hazırlama ve `.backup` dizini silinmeden bırakılır). Birden çok sunucu sürecine karşı eşzamanlı erişim işletim sistemi dosya kilidiyle (`dataset_split_ledger.jsonl.lock`) korunur.
   - Aynı SHA-256 (dosya adı değiştirilse veya farklı bir `study_id` verilse bile) hem `ayar` (`calibration`) hem `sınama` (`validation`) rolünde kullanılırsa — hangi sırada olursa olsun veya `calibration_sha256s` listesiyle çakışırsa — `leakage_detected = true` işaretlenir, önceki çalışma kimliğini de içeren açık uyarı eklenir ve `bağımsız sınama` etiketi kaldırılır.
   - Defter okunurken yalnızca dosya yoksa (`NotFound`) boş kabul edilir; diğer okuma hataları açık hata (`Err`) döner. Defterde bozuk JSONL satırı tespit edilirse satır sessizce atlanmaz: açık uyarı üretilir ve `bağımsız sınama` etiketi verilmez (kurtarma için bkz. §5.1).
   - `"bağımsız sınama"` etiketi **yalnızca** `role == validation`, `leakage_detected == false`, `synthetic == false` ve defterde bozuk JSONL satırı bulunmaması koşullarının tamamı sağlandığında verilir.
   - **Önemli — sonradan `ayar` olarak kullanılan dosyalar:** Önce `sınama` olarak değerlendirilip `"bağımsız sınama"` etiketi alan bir dosya **sonradan** (aynı veya farklı bir `study_id` altında) `ayar` (kalibrasyon) verisi olarak kullanılırsa, önceden kaydedilmiş veya dışa aktarılmış eski rapor dosyaları (`report.md`, `comparison_report.json`, `comparison_report.html`, `user_import.json`) geriye dönük değiştirilmez; dolayısıyla o eski rapordaki `"bağımsız sınama"` etiketi **geçersiz** kalır. Bir raporu yayımlamadan önce güncel defter durumunu denetleyin veya karşılaştırmayı yeniden çalıştırın.

### 5.1. Bozuk Defter Satırı (`dataset_split_ledger.jsonl`) Kurtarma Adımları

Defter uyarısı (`bozuk JSONL satırı tespit edildi (satır: ...)`) görüldüğünde **uyarıyı susturmak için tüm defter dosyasını silmeyin** — dosyayı silmek geçmiş `ayar`/`sınama` kayıtlarını kaybederek gerçek veri sızıntısını gizler. Bunun yerine aşağıdaki adımları izleyin:

1. **Yazıcıları durdurun ve yedek alın:** `df-server` sürecini durdurun (veya `calibration/results/dataset_split_ledger.jsonl.lock` kilidini tutan hiçbir karşılaştırma kalmadığından emin olun) ve `calibration/results/dataset_split_ledger.jsonl` dosyasını tarihli bir yedek kopyaya (ör. `dataset_split_ledger.jsonl.bak`) alın.
2. **Belirtilen satır numarasını inceleyin:** Uyarıda bildirilen 1-tabanlı satır numarasını açıp sorunun kaynağını belirleyin (kesintiye uğramış/kırpılmış JSON satırı, yeni satır olmadan birleşmiş iki JSON nesnesi, geçersiz 64 haneli `sha256`, ya da `[A-Za-z0-9_-]` / 1–64 karakter kuralını ihlal eden `study_id`).
3. **Yalnızca bozuk satırı onarın veya karantinaya alın:**
   - **Kayıt eksiksiz kurtarılabiliyorsa** (ör. satır sonu olmadan birleşmiş iki kayıt veya arşivlenmiş `user_import.json` / `comparison_report.json` dosyasından tam `sha256`, `role` (`"calibration"` / `"validation"`), `file_name`, `study_id`, `endpoint`, `unix_time_s` değerleri doğrulanabiliyorsa): satırı her satırda tek geçerli JSON nesnesi olacak biçimde onarın:
     ```json
     {"sha256":"<64-hex>","role":"calibration","file_name":"...","study_id":"...","endpoint":"/api/user-compare","unix_time_s":1700000000}
     ```
   - **Satır onarılamayacak kadar bozulmuşsa ve özgün SHA-256 / rol bilgisi kurtarılamıyorsa:** geçerli tüm satırları koruyarak yalnızca bozuk satırı defterden çıkarıp ayrı bir denetim dosyasına (ör. `calibration/results/dataset_split_ledger.corrupt.log`) taşıyın. Kaybolan satır geçmiş bir `ayar` (kalibrasyon) koşusuna ait olabilecekse, ilgili ölçüm dosyasının SHA-256 özetini deftere `ayar` olarak yeniden işleyin (veya sonraki doğrulama isteklerinde `calibration_sha256s` içinde verin); geçmiş `ayar` kullanımı doğrulanamıyorsa o çalışmadaki dosyalar için `"bağımsız sınama"` iddiasında bulunmayın.
4. **UTF-8 ve JSONL bütünlüğünü doğrulayın:** Düzenlenmiş dosyanın geçerli UTF-8 olduğundan ve boş olmayan her satırın geçerli bir JSON nesnesi olarak ayrıştırıldığından emin olun (`python3 -c "import json; [json.loads(l) for l in open('calibration/results/dataset_split_ledger.jsonl', encoding='utf-8') if l.strip()]"`). Ardından `df-server`'ı yeniden başlatıp `run_id` boş bir salt-okunur kontrol (`POST /api/user-compare`, `dataset_role: "sınama"`) ile bozuk satır uyarısının kalktığını doğrulayın.

---

## 6. Kodda Zorlanan Sınırlar

| Sınır / Kural | Değer / Davranış |
|---|---|
| HTTP istek gövdesi (`MAX_BODY_BYTES`) | En fazla `24 MiB` (aşım HTTP `413`). |
| ANSI N42.42 kanal sayısı (`MAX_SPECTRUM_CHANNELS`) | En fazla `1 000 000` kanal (sıkıştırılmış `CountedZeroes` açılımı dahil). |
| Olay listesi karşılaştırması (`/api/user-compare`, `compare`) | Ölçümde `≥ 10` kanal, pozitif toplam sayım; simülasyonda `≥ 100` pozitif (`> 0`) olay gerekir. |
| Gruplanmış spektrum karşılaştırması (`/api/exp-compare`, `compare_binned_spectrum`) | Ölçüm ve simülasyonda `≥ 2` kutu; sonlu ve negatif olmayan sayımlar; kesin artan eksen. |
| Dalga formu karşılaştırması (`compare_waveform`) | `≥ 2` örnek (otomatik taban gürültüsü tahmini için `≥ 4` örnek ve sıfırdan büyük standart sapma), kesin artan zaman ekseni ve zaman örtüşmesi gerekir. |
| `peak_half_width` | Sonlu ve `(0, 1)` açık aralığında (varsayılan `0.15`). |
| `study_id` | 1–64 karakter, yalnızca ASCII `[A-Za-z0-9_-]` (varsayılan `"default"`). |
| `run_id` | Yalnızca ASCII `[A-Za-z0-9_-]` (yol geçişi reddedilir). |
| `calibration_sha256s` | Her öge 64 onaltılık karakter olmalı ve `dataset_role` belirtilmiş olmalıdır. |
| HTML rapor güvenliği | Tüm kullanıcı ve dinamik metinler `escape_html` ile kaçırılır; `<script>` etiketi üretilmez; `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src data:;` başlığı gömülür. |

---

## 7. Hangi Durumda Güvenilmemeli?

Aşağıdaki koşullardan biri varsa $\chi^2/\mathrm{ndf}$, tepe farkı veya doğrulama etiketine **güvenmeyin**:

1. **Sentetik örnek veri (`ÖLÇÜM DEĞİL`):** Örnek dosyalar yalnızca yazılım akışını test etmek içindir; fiziksel doğrulama kanıtı değildir.
2. **Veri sızıntısı, bozuk/silinmiş defter veya sonradan ayar olarak kullanılan dosya:** `leakage_detected = true` veya bozuk JSONL uyarısı varsa sonuç bağımsız değerlendirme değildir (bozuk satır kurtarma adımları için bkz. §5.1). Bir dosya önce `sınama` olarak raporlanıp `"bağımsız sınama"` etiketi aldıktan sonra **sonradan `ayar` (kalibrasyon) verisi olarak kullanılırsa**, daha önce üretilmiş eski rapordaki `"bağımsız sınama"` etiketi otomatik güncellenmez ve **geçersiz kalır**; bu eski rapora bağımsız doğrulama kanıtı olarak güvenmeyin. Ayrıca `calibration/results/dataset_split_ledger.jsonl` silinirse önceki sızıntı kayıtları kaybedilir.
3. **Fotopik hizalama (`align_photopeak = true`) açıkken konum farkı:** Hizalama açıkken $\Delta\mu = 0$ tanım gereğidir; gerçek kazanç/kalibrasyon hatası `scale` faktörüne taşınır. Ayrıca yanlış pik eşleşmesi (ör. düşük enerjili gürültü kenarı veya farklı izotop piki) tüm spektrumu yanlış ölçekleyebilir.
4. **Kurulum uyuşmazlığı:** Karşılaştırma kapısı form alanlarının doldurulduğunu kontrol eder; ancak girdiğiniz kristal/sensör/gerilim/sıcaklık bilgisinin seçilen `run_id` simülasyon projesiyle fiziksel olarak birebir örtüştüğünü otomatik doğrulamaz.
5. **Düşük sayımlı kutular ve `ndf = 0`:** Kutularda sayım çok küçükse (ör. $< 5$), Gauss/Pearson varyans yaklaşımı ($\sigma_i^2 = m_i + \text{norm}^2 s_i$) sapar; boş kutular atlandığı için `ndf = 0` olabilir ve $\chi^2/\mathrm{ndf}$ tanımsızdır.
6. **Yüksek istatistikli spektrumlarda sistematik sapmalar:** Çok yüksek sayımlarda sayım istatistiği çok küçülür; küçük bir arka plan, ölü zaman/yığılma, saçılma geometrisi veya kalibrasyon doğrusalsızlığı bile $\chi^2/\mathrm{ndf} \gg 1$ üretir. Tersine, aşırı büyük `user_uncertainty` değerleri gerçek model hatalarını gizler.
7. **Gruplanmış KS $p$-değeri:** KS testi sürekli dağılımlar için türetilmiştir; geniş kutulu histogramlarda yaklaşım tutucudur (gerçekten daha büyük $p$ verebilir).
8. **`direct_fallback` tepe tahmini:** Raporda `direct_fallback` uyarısı görünüyorsa 5-parametreli Gauss uyumu yapılamamıştır; konum belirsizliği `0` raporlanır ve asimetrik/çift piklerde FWHM güvenilir değildir.
9. **Yeniden gruplamada (rebin) komşu kutular arası kovaryans:** Simülasyon ve ölçüm kutu kenarları birebir örtüşmediğinde (farklı/kesirli kutu genişlikleri, kaydırılmış kenarlar veya `align_photopeak = true` ile eksen ölçekleme) bir kaynak kutu komşu hedef kutulara paylaştırılır ve komşu kutular arasında pozitif kovaryans ($\mathrm{Cov}(s_i, s_{i'}) = \sum_j f_{i,j} f_{i',j} c_j > 0$) doğar. Raporlanan $\chi^2$, $\chi^2/\mathrm{ndf}$ ve `pull` değerleri yalnızca köşegen varyansı kullanıp bu komşu kutu kovaryansını **yok saydığından**, raporda yeniden gruplama kovaryans uyarısı varsa $\chi^2/\mathrm{ndf}$ değerine bağımsız-kutu istatistiği olarak güvenmeyin.
10. **Dalga formunda darbe öncesi olmayan `EstimatedNoise` taban çizgisi:** Kullanıcı belirsizliği verilmediğinde `EstimatedNoise` ilk $n_{\text{bl}}$ örneği gürültü tabanı sayar. Darbe veya bir önceki darbenin kuyruğu bu pencereye giriyorsa (raporda `EstimatedNoise` uyarısı görünür) kestirilen $\sigma$ yapay olarak büyür ve $\chi^2/\mathrm{ndf}$ gerçeğinden düşük görünür; bu durumda örnek başına `user_uncertainty` sağlayın.
11. **Çıkarılmamış arka plan, doygunluk (clipping) veya farklı canlı süreler:** Arka plan çıkarılmadan ya da ölü zaman/yığılma hesaba katılmadan yapılan `live_time` veya `none` karşılaştırmaları sistematik olarak sapar.
12. **Kapsamlı dış laboratuvar doğrulaması:** Bu kullanıcı arayüzü akışı `experimental` durumundadır; birim ve regresyon testleriyle (el ile hesaplanabilir spektrumlar, yeniden gruplama, sızıntı tespiti, XSS kaçışı) sınanmıştır, ancak geniş kör laboratuvar veri kümeleri üzerinde istatistiksel doğrulama oranları **ÖLÇÜLMEDİ**.
