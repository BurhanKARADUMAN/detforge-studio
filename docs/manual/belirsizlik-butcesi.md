# Belirsizlik Bütçesi — `df-opt` / `df-server`

> **Durum:** `experimental` (analitik doğrulama testleri geçer; gerçek laboratuvar belirsizlik bütçelerine karşı dış doğrulama **ÖLÇÜLMEDİ**).
> **UI konumları:** **MCA Spektroskopi** (`#tab-mca` → `#mcaUqBudgetBox` özet şeridi) ve **Optimizasyon & UQ** (`#tab-optuq` → `#uqBudgetCard` tam bütçe paneli).
> **HTTP API:** `POST /api/uncertainty-budget` ve geriye dönük uyumlu `POST /api/resolution-budget`.
> **English guide:** [`docs/manual/en/uncertainty-budget.md`](en/uncertainty-budget.md).
> **İlgili kılavuzlar:** [`optimizasyon-uq.md`](optimizasyon-uq.md), [`olcum-karsilastirma.md`](olcum-karsilastirma.md).

---

## 1. Amaç ve Kapsam

**Belirsizlik bütçesi** motoru (`crates/df-opt/src/budget.rs` ve `crates/df-server/src/uq_budget_api.rs`), bir dedektör sonucunun (**Enerji FWHM**, **LCE**, **CTR**, **Algılama Verimi** veya özel doğrusal/analitik bir fonksiyon) toplam belirsizliğini iki ana bileşene ayırır:

1. **İstatistiksel belirsizlik (Tip A / sonlu sayım):** Sonlu olay veya foton sayısından gelen varyans ($\sigma_{\text{stat}}^2$).
2. **Girdi parametresi belirsizliği (Tip B / model girdileri):** Belirsiz fiziksel ve elektronik parametrelerin (kazanç, ENF, sargı yansıtıcılığı, $N_{\text{pe}}$, SPTR, $\mu$, kalınlık vb.) ileri modelden Monte Carlo / yarı-Monte Carlo (Sobol / LHS / MC) örnekleme ile yayılması ($\mathrm{Var}_{\text{param}}$).

Motor her girdi parametresini simetrikleştirilmiş Saltelli (2010) / Jansen (1999) **Sobol toplam duyarlılık indeksine** ($S_{T,i}$; `POST /api/opt` `uq` moduyla aynı `Sobol S₁ / S_T (Saltelli/Jansen)` tahmincisi) göre en çok katkı yapandan aza sıralar, `%68` ve `%95` güven aralıklarını hesaplar ve her girdinin **belirsizlik kaynağını** açıkça etiketler:
- `veri sayfası` (`datasheet`),
- `kullanıcı` (`user`),
- `varsayım` (`assumption`) — kaynağı boş veya `None` bırakılan girdiler otomatik olarak `"varsayım"` (`source_was_assumed = true`) diye işaretlenir.

---

## 2. Adım Adım Kullanım

### 2.1. Hızlı Özet: MCA Spektroskopi Sekmesi (`#tab-mca`)

1. Sol panelde projenizi ayarlayıp **Çalışmayı Hesapla** düğmesine basın.
2. **MCA Spektroskopi** sekmesine geçtiğinizde Knoll çözünürlük bütçesinin hemen altında **Belirsizlik Bütçesi (Enerji FWHM)** kartı (`#mcaUqBudgetBox`) görünür.
3. Kart `FWHM = değer ± 1σ [%]` özetini, toplam varyans katkı çubuğunu, her katkının kaynak etiketini (`veri sayfası`, `kullanıcı`, `varsayım (oto)`, `istatistik`) ve `%95 CI` aralığını gösterir.
4. Girdi belirsizliklerini düzenlemek veya LCE / CTR / Verim bütçesi çıkarmak için **Detaylı Bütçe (Opt & UQ) →** düğmesine tıklayın.

### 2.2. Ayrıntılı Bütçe: Optimizasyon & UQ Sekmesi (`#tab-optuq`)

1. **Optimizasyon & UQ** sekmesini açıp **Belirsizlik Bütçesi** kartına (`#uqBudgetCard`) inin.
2. **Sonuç** açılır listesinden hedef büyüklüğü seçin:
   - `Enerji FWHM [%]` (`energy_fwhm`, ileri model `resolution_budget`),
   - `LCE — Işık Toplama Verimi [%]` (`lce`),
   - `CTR — Zamanlama Çözünürlüğü [ps]` (`ctr`),
   - `Algılama Verimi [%]` (`efficiency`).
3. İsterseniz **⇄ Aktif Çalışmadan Al** düğmesiyle mevcut simülasyondan (MCA, Optik veya Çakışma & TOF) nominal değerleri ve sayımları tabloya aktarın; varsayılan şablona dönmek için **Varsayılanlar** düğmesini kullanın.
4. Girdi tablosunda her parametre için şunları düzenleyin:
   - **Nominal:** Merkezi parametre değeri,
   - **± Belirsizlik:** `Normal (1σ)` için standart sapma $\sigma$; `Düzgün (±a)` veya `Üçgen (±a)` için yarı genişlik $a$,
   - **Dağılım:** `Normal (1σ)`, `Düzgün (±a)` veya `Üçgen (±a)`,
   - **Belirsizlik Kaynağı:** `veri sayfası`, `kullanıcı`, `varsayım` veya `belirtilmedi (→ varsayım)`.
5. Üst araç çubuğundan örnekleme ayarlarını belirleyin:
   - **Örnekleme:** `Sobol` (varsayılan), `LHS` veya `MC`,
   - **Örnek (N):** `64..16384` (UI varsayılanı `2048`),
   - **İstatistik Sayım:** Olay/foton sayısı $N$ (`0` yapılırsa istatistiksel bileşen sıfır alınır),
   - **Korelasyon ρ:** `0..0.95` ortak faktör korelasyonu (bağımsız girdiler için `0`).
6. **▶ Belirsizlik Bütçesi Hesapla** düğmesine basın.
7. Sonuçları inceleyin:
   - **Kaynak denetim şeridi:** Kaç girdinin `"varsayım"` etiketli olduğunu ve bunlardan kaçının kaynak belirtilmediği için otomatik atandığını gösterir.
   - **Özet kartları:** `Değer ± Toplam Belirsizlik (1σ)`, `Güven Aralıkları (%68 / %95)`, `İstatistik vs Parametre Ayrımı` ve `Baskın Katkı & Kaynak Denetimi`.
   - **Katkı Çubuk Grafiği (`#canvasUqBudgetBars`) & Sıralı Tablo:** İstatistiksel ve parametre bileşenlerini toplam varyans payına göre büyükten küçüğe listeler; her parametre için `Sobol S₁ / S_T`, `±σ`, `Pay [%]` ve renk kodlu kaynak etiketi görünür.

### 2.3. HTTP API

- **Genel bütçe ucu (`POST /api/uncertainty-budget`):**
  ```json
  {
    "observable": "lce",
    "unit": "%",
    "sampling": "sobol",
    "n_samples": 4096,
    "seed": 2026,
    "rho": 0.0,
    "statistical_counts": 20000,
    "parameters": [
      { "name": "reflectivity", "nominal": 0.94, "half_width": 0.03, "distribution": "uniform", "source": "veri sayfası" },
      { "name": "coupling_eff", "nominal": 0.88, "sigma": 0.04, "distribution": "normal" },
      { "name": "area_fraction", "nominal": 0.92, "half_width": 0.02, "distribution": "uniform", "source": "kullanıcı" },
      { "name": "atten_length_mm", "unit": "mm", "nominal": 400.0, "sigma": 40.0, "distribution": "normal", "source": "datasheet" },
      { "name": "length_mm", "unit": "mm", "nominal": 20.0, "half_width": 0.2, "distribution": "uniform", "source": "user" }
    ]
  }
  ```
  `coupling_eff` için `source` verilmediğinden yanıtta `source: "assumption"`, `source_label_tr: "varsayım"`, `source_was_assumed: true` döner. Yöntem/yorum uyarıları (ör. `sampling: "sobol"` iken `n_samples` ikinin kuvveti değilse veya `rho > 0` ise) yanıttaki isteğe bağlı `warnings` dizisinde döndürülür (uyarı yoksa alan atlanır).

  Özel doğrusal model (`model: "linear"`) için `offset` ($b$) ve her parametrede `coefficient` ($c_i$, varsayılan `1.0`) verilebilir.

- **Geriye dönük uyumlu çözünürlük bütçesi (`POST /api/resolution-budget`):**
  Mevcut Knoll alanlarına ek olarak isteğe bağlı `parameter_uncertainties`, `statistical_sigma_pct`, `statistical_counts`, `n_samples`, `seed`, `sampling`, `rho` gönderildiğinde yanıta `uncertainty_budget` nesnesi eklenir; bu alanlar verilmezse yanıt eski şemayla birebir aynıdır.

---

## 3. Formüller

### 3.1. Girdi Dağılımları ve Örnek Dönüşümü ($u \in [0, 1]$)

| Dağılım (`distribution`) | Parametre | Standart Belirsizlik $\sigma_x$ | Varyans $\mathrm{Var}(x)$ | Nominalden Sapma $\Delta x(u)$ |
|---|---|---|---|---|
| `normal` | `sigma` ($\sigma$) | $\sigma$ | $\sigma^2$ | $\sigma\,\Phi^{-1}(u)$ (Acklam rasyonel yaklaşımı, göreli hata $< 1.15 \times 10^{-9}$) |
| `uniform` (GUM Tip B) | `half_width` ($a$) | $a / \sqrt{3}$ | $a^2 / 3$ | $a\,(2u - 1)$ |
| `triangular` (simetrik) | `half_width` ($a$) | $a / \sqrt{6}$ | $a^2 / 6$ | $a(\sqrt{2u} - 1)$ ($u < 0.5$); $\;a(1 - \sqrt{2(1 - u)})$ ($u \ge 0.5$) |

(`uniform` veya `triangular` için API'de `half_width` yerine `sigma` verilirse sırasıyla $a = \sigma\sqrt{3}$ ve $a = \sigma\sqrt{6}$ kullanılır.)

### 3.2. İstatistiksel Bileşen (Tip A)

Doğrudan `statistical_sigma` verilmez de `statistical_counts` $= N$ verilirse:

- **Enerji FWHM ve CTR** (`from_fwhm_counts`):
  $$\sigma_{\text{stat}} = \frac{|\text{nominal}|}{\sqrt{2 N}}$$
- **LCE ve Algılama Verimi** (`from_binomial_trials`, $p = \text{nominal}/\text{scale} \in [0,1]$, `%` için $\text{scale} = 100$):
  $$\sigma_{\text{stat}} = \text{scale}\,\sqrt{\frac{p(1 - p)}{N}}$$
- **Özel büyüklükler** (`from_poisson_counts`):
  $$\sigma_{\text{stat}} = \frac{|\text{nominal}|}{\sqrt{N}}$$

### 3.3. Örnekleme, Korelasyon, Toplam Varyans ve Güven Aralıkları

- **Bağımsız örnekleme (`rho = 0`):**
  - `sobol`: boyut $j$ için $(j+1)$. asal tabanda deterministik doğrusal basamak karıştırmalı (`r' = (r · mult_j) mod p_j`, boyut 0 taban-2 için `mult_0 = 1`) genelleştirilmiş van der Corput (Halton) düşük-discrepancy dizisi (en fazla 64 parametre; $A$ ve $B$ matrisleri için $2d \le 128$ sütun). Taban-2 katmanlama dengesi için $N$'in ikinin kuvveti ($2^m$) olması önerilir; `n_samples` ikinin kuvveti değilse hesaplama yine çalışır ancak `warnings` alanına en yakın ikinin kuvvetlerini içeren uyarı eklenir.
  - `lhs`: Latin Hiperküp örnekleme ($A$ için `seed`, $B$ için bağımsız `seed ^ 0x9E3779B97F4A7C15`).
  - `mcm`: bağımsız sözde rastgele örnekleme ($A$ için `seed`, $B$ için `seed ^ 0x9E3779B97F4A7C15`).
- **Korelasyonlu örnekleme (`rho ∈ (0, 1)` — Gauss kopula):** Her örnek $k$ için bağımsız standart normal ortak faktör $g_k \sim \mathcal{N}(0, 1)$ ve $e_{k,i} \sim \mathcal{N}(0, 1)$ üretilir:
  $$z_{k,i} = \sqrt{\rho}\,g_k + \sqrt{1 - \rho}\,e_{k,i} \sim \mathcal{N}(0, 1), \qquad u_{k,i} = \Phi(z_{k,i}) \in (0, 1)$$
  ($\Phi$ standart normal CDF; kayan nokta uç taşmasına karşı $[10^{-15}, 1 - 10^{-15}]$ açık aralığı korunarak `0` ve `1` — dolayısıyla $\Phi^{-1}(0)$ ve $\Phi^{-1}(1)$ — oluşmaz). $z$ kırpılmaz (`clamp`) ve min-max yeniden ölçekleme yapılmaz; bu sayede $u_{k,i} \sim \mathrm{Uniform}(0, 1)$ marjinal dağılımı ve ters CDF dönüşümü sonrası tüm girdi marjinal varyansları (`Normal`, `Uniform`, `Triangular`) korunur. Normal marjinallerde çiftler arası korelasyon $\rho$, Uniform marjinallerde $\frac{6}{\pi}\arcsin(\rho/2)$ olur. `rho > 0` verildiğinde `sampling` seçiminden bağımsız olarak Gauss kopula PRNG kullanılır.
- **Varyans bileşimi:** $A$ matrisinin fiziksel örnekleri üzerinde değerlendirilen model çıktıları $y_{A,k} = f(\mathbf{x}_{A,k})$ için örneklem ortalaması $\bar{y}$ ve varyansı $\mathrm{Var}_{\text{param}} = \frac{1}{N}\sum_{k=1}^N (y_{A,k} - \bar{y})^2$ hesaplanır:
  $$\mathrm{Var}_{\text{total}} = \sigma_{\text{stat}}^2 + \mathrm{Var}_{\text{param}}, \qquad \sigma_{\text{total}} = \sqrt{\mathrm{Var}_{\text{total}}}$$
- **Güven aralıkları (`ci68`, `ci95`):**
  - Yalnız parametre dağılımı (`parameter_ci`): sıralı $y_{A,k}$ üzerinde doğrusal enterpolasyonlu kuantiller $[q(0.16),\, q(0.84)]$ (`%68`) ve $[q(0.025),\, q(0.975)]$ (`%95`).
  - Birleşik aralık (`ci`): $\sigma_{\text{stat}} > 0$ ve $\mathrm{Var}_{\text{param}} > 0$ ise $y_{\text{total},k} = y_{A,k} + \varepsilon_k$ ($\varepsilon_k \sim \mathcal{N}(0, \sigma_{\text{stat}}^2)$, deterministik akışla) üzerinde aynı kuantiller; $\mathrm{Var}_{\text{param}} = 0$ ise $\bar{y} \pm z_{68}\sigma_{\text{stat}}$ ($z_{68} \approx 0.99446$) ve $\bar{y} \pm z_{95}\sigma_{\text{stat}}$ ($z_{95} \approx 1.95996$).

### 3.4. Sobol Duyarlılık İndeksleri ve Varyans Payı

Belirsizlik bütçesi gerçek varyans tabanlı Sobol indekslerini (`uq::sobol_indices_saltelli`) iki bağımsız $N \times d$ örnek matrisi $A$ ve $B$ üzerinden hesaplar. Her girdi $i \in \{1,\dots,d\}$ için $A_B^{(i)}$ ($A$'nın yalnızca $i.$ sütunu $B$'den) ve $B_A^{(i)}$ ($B$'nin yalnızca $i.$ sütunu $A$'dan) melez matrisleri değerlendirilir; ortak ortalama $\hat{\mu} = \frac{1}{2N}\sum_{k=1}^N (y_{A,k} + y_{B,k})$ ve ortak varyans $\hat{V} = \frac{1}{2N}\sum_{k=1}^N \big[(y_{A,k} - \hat{\mu})^2 + (y_{B,k} - \hat{\mu})^2\big]$ kullanılır:

- **Birinci derece (ana etki) indeksi ($S_{1,i}$, simetrikleştirilmiş Saltelli 2010 Denk. b):**
  $$S_{1,i} = \mathrm{clamp}\!\left(\frac{1}{2 N \hat{V}} \sum_{k=1}^N \Big[(y_{B,k} - \hat{\mu})(y_{AB,k}^{(i)} - y_{A,k}) + (y_{A,k} - \hat{\mu})(y_{BA,k}^{(i)} - y_{B,k})\Big],\; 0,\; 1\right)$$
- **Toplam etki indeksi ($S_{T,i}$, simetrikleştirilmiş Jansen 1999 / Saltelli 2010 Denk. f):**
  $$S_{T,i} = \mathrm{clamp}\!\left(\frac{1}{4 N \hat{V}} \sum_{k=1}^N \Big[(y_{A,k} - y_{AB,k}^{(i)})^2 + (y_{B,k} - y_{BA,k}^{(i)})^2\Big],\; 0,\; 1\right)$$
- **Uç durumlar:** Tek değişkenli ($d = 1$) ve sabit olmayan ($\hat{V} > 0$) modellerde $S_{1,0} = S_{T,0} = 1$ analitik olarak kesindir; sabit modellerde ($\hat{V} = 0$) tüm indeksler `0` döner.
- **Sıralama ve varyans payı:** Girdiler $S_{T,i}$'ye göre büyükten küçüğe sıralanır (`rank = 1` en baskın girdi). Her parametreye atfedilen varyans ve yüzde payı:
  $$w_i = \frac{S_{T,i}}{\sum_j S_{T,j}}, \qquad \mathrm{Var}_i = w_i\,\mathrm{Var}_{\text{param}}, \qquad \sigma_i = \sqrt{\mathrm{Var}_i}, \qquad \mathrm{Pay}_i\,[\%] = 100\,\frac{\mathrm{Var}_i}{\mathrm{Var}_{\text{total}}}$$
  İstatistik payı $100\,\sigma_{\text{stat}}^2 / \mathrm{Var}_{\text{total}}$ ile tüm parametre paylarının toplamı `%100`'dür. Bağımsız doğrusal modellerde $y = b + \sum_i c_i x_i$ için kapalı form $\mathrm{Var}_{\text{param}} = \sum_i c_i^2 \mathrm{Var}(x_i)$ ve $S_{1,i} = S_{T,i} = c_i^2 \mathrm{Var}(x_i) / \mathrm{Var}_{\text{param}}$ (`closed_form_linear_budget`), doğrusal olmayan etkileşimli modellerde ise (ör. Ishigami–Homma ve $x_1^2 x_2$) analitik Sobol $S_{1,i}$ / $S_{T,i}$ değerleri örnek sayısı $N$ arttıkça yakınsar.
- **Korelasyonlu girdide Sobol yorumunun sınırı (`rho > 0`):** Saltelli/Jansen sütun değişimi ($A_B^{(i)}$, $B_A^{(i)}$) $X_i$ ile $X_{\sim i}$ arasındaki korelasyonu kırarak bağımsız girdi varsayımı altında örnekleme yapar. Bu nedenle `rho > 0` iken $\mathrm{Var}_{\text{total}}$ ve güven aralıkları Gauss kopula korelasyonunu doğru yansıtır; ancak $S_{1,i}$, $S_{T,i}$ ve parametre başına paylar korelasyon kaynaklı kovaryans terimlerini ayrıştıramaz ve çıktıda `warnings` alanıyla açıkça yaklaşık referans olarak uyarılır.

### 3.5. Sunucudaki Yerleşik İleri Modeller (`uq_budget_api.rs`)

| `model` | Formül ($k_{\text{FWHM}} = 2.354820045$) | Kabul Edilen Parametre Adları |
|---|---|---|
| `resolution_budget` | $N_{\text{pe}} = \max\!\big(1,\, \frac{Q_{\text{pC}}\cdot 10^{-12}}{e\,G}\big)$, $R_{\text{stat}} = 100\frac{k_{\text{FWHM}}}{\sqrt{N_{\text{pe}}}}$, $R_{\text{ENF}} = 100\,k_{\text{FWHM}}\sqrt{\frac{\text{ENF}-1}{N_{\text{pe}}}}$, $R_{\text{elec}} = 100\,k_{\text{FWHM}}\frac{\sigma_{\text{noise}}}{V_{\text{peak}}}$, $R = \sqrt{R_{\text{stat}}^2 + R_{\text{ENF}}^2 + R_{\text{elec}}^2 + R_{\text{intr}}^2}$ | `photopeak_mv`, `baseline_noise_rms_mv`, `mean_charge_pc`, `sensor_gain`, `excess_noise_factor`, `r_intrinsic_pct` |
| `lce` | $\mathrm{LCE} = c_{\text{coupl}}\,R_{\text{wrap}}\,f_{\text{area}}\,\exp(-L/\lambda_{\text{att}})$ (`%` için $\times 100$) | `coupling_eff`, `reflectivity`, `area_fraction`, `length_mm`, `atten_length_mm` |
| `ctr` | $\sigma_{\text{phot}} = 1000\sqrt{\tau_r \tau_d / N_{\text{pe}}}$ [ps], $\sigma_{\text{sptr}} = \text{SPTR}/\sqrt{N_{\text{pe}}}$, $\mathrm{CTR} = k_{\text{FWHM}}\sqrt{2(\sigma_{\text{phot}}^2 + \sigma_{\text{sptr}}^2 + \sigma_{\text{elec}}^2)}$ [ps] | `n_pe`, `tau_rise_ns`, `tau_decay_ns`, `sptr_ps`, `elec_jitter_ps` |
| `efficiency` | $\varepsilon = \varepsilon_{\text{geom}}\,(1 - e^{-\mu d})\,f_{\text{photo}}\,f_{\text{live}}$ (`%` için $\times 100$) | `geom_eff`, `mu_per_cm`, `thickness_cm`, `photofraction`, `live_fraction` |
| `linear` | $y = \text{offset} + \sum_i c_i x_i$ | Kullanıcı tanımlı benzersiz adlar |

---

## 4. Kodda Zorlanan Sınırlar

| Alan / Kural | Sınır |
|---|---|
| Örnek sayısı (`n_samples`) | Çekirdek `≥ 2`; HTTP API `[2, 16384]` (varsayılan `4096`); UI `[64, 16384]` (varsayılan `2048`). `sampling = "sobol"` (`rho = 0`) iken ikinin kuvveti değilse `warnings` döner. |
| Parametre sayısı | En fazla `64` (`MAX_PARAMS`, `MAX_SOBOL_DIM`). |
| Korelasyon (`rho`) | Sonlu ve `[0, 1)` aralığında (UI `0..0.95`). |
| Belirsizlik büyüklükleri | `sigma >= 0`, `half_width >= 0`, `statistical_sigma >= 0`, `statistical_counts >= 1`, tüm nominal/katsayı değerleri sonlu. |
| Parametre adları | Boş olamaz, tekrar edemez; yerleşik modeller yalnızca kendi tablosundaki adları kabul eder (aksi halde HTTP `400` / `OptError`, panik yok). |
| Belirsizlik kaynağı (`source`) | `veri sayfası`/`datasheet`/`catalog`/`katalog`, `kullanıcı`/`user`/`measured`/`ölçüm`, `varsayım`/`assumption`/`default`/`estimated`/`tahmin` veya boş/`None` (`→ varsayım`). Bilinmeyen metin reddedilir. |

---

## 5. Hangi Durumda Güvenilmemeli?

Aşağıdaki durumlarda belirsizlik bütçesi çıktısına **tek başına güvenmeyin**:

1. **Baskın katkılar `"varsayım"` (`assumption`) etiketliyse:** Özellikle `source_was_assumed = true` (kaynak belirtilmediği için otomatik atanmış) girdiler baskınsa, hesaplanan $\pm 1\sigma$ ve `%95 CI` gerçek ölçüm belirsizliğini değil, yalnızca varsayılan aralıkların duyarlılığını yansıtır.
2. **MCA sekmesindeki otomatik hızlı özet (`#mcaUqBudgetBox`):** Bu şerit hızlı ön izleme için bazı sabit göreli belirsizlikler (ör. `sensor_gain ±%10`, kaynaksız `excess_noise_factor ±0.04`, `mean_charge_pc ±%3`) kullanır. Yayın veya raporlamadan önce **Optimizasyon & UQ** sekmesinde her parametreyi gerçek veri sayfası/ölçüm değerleriyle güncelleyin.
3. **Model (yapısal) belirsizliği bütçeye dahil değildir:** Yerleşik `resolution_budget`, `lce`, `ctr` ve `efficiency` modelleri kapalı-form analitik yaklaşımlardır; tam 3B optik ışın izleme, Geant4 çoklu saçılma, kristal oransızlık eğrisi, SiPM mikrohücre doygunluğu, DOI veya elektronik kırpılma etkileri yeniden simüle edilmez. İleri modelin kendisi gerçek fizikte sistematik hata taşıyorsa bütçe dar ve kayık çıkabilir.
4. **Korelasyonlu girdiler (`rho > 0`):** Gauss kopula ortak faktör modeli tüm parametre çiftlerine aynı pozitif latent korelasyon $\rho$ uygular; negatif korelasyon veya parametre çiftine özel kovaryans matrisi desteklenmez. Marjinal dağılımlar, toplam varyans ve güven aralıkları korelasyonu doğru yansıtsa da Saltelli/Jansen $S_{1,i}$ / $S_{T,i}$ ayrışımı sütun değişimi sırasında girdi korelasyonunu kırdığından bağımsız girdi yaklaşımıdır (kovaryans terimleri parametrelere tekil biçimde bölüştürülemez); çıktı bu durumu `warnings` alanında raporlar.
5. **Güçlü doğrusal olmayan etkileşimler ($\sum S_{T,i} > 1.1$):** Etkileşim terimi ayrı bir çubuk olarak gösterilmez; parametre varyans payları $w_i = S_{T,i}/\sum S_{T,j}$ ile orantılı dağıtılır. `sobol_total_sum` değeri `1.0`'dan belirgin biçimde büyükse bireysel payları yaklaşık sıralama göstergesi olarak okuyun.
6. **Fiziksel sınır kırpmaları:** Yerleşik modellerde verim/oran büyüklükleri `[0, 1]` aralığına, pozitif uzunluk/kazanç ve `excess_noise_factor >= 1` büyüklükleri alt sınıra kırpılır. Geniş `Normal` belirsizlikler bu sınırlara çarparsa çıktı dağılımı kesilir ve varyans olduğundan küçük çıkabilir (`resolution_budget` modeli kırpma oluştuğunda bunu `warnings` dizisinde bildirir; sınırlı aralıklar için `Düzgün` veya `Üçgen` dağılım düşünün).
7. **Düşük veya ikinin kuvveti olmayan örnek sayısı ($N$):** `n_samples < 512` değerlerinde `%95 CI` uçları ve küçük katkılı parametrelerin Sobol indeksleri örnekleme gürültüsünden etkilenir. `Sobol` örneklemesinde taban-2 dengesi için ikinin kuvveti ($N = 2^m$, ör. `1024`, `2048`, `4096`) seçin; aksi durumda `warnings` alanındaki uyarıya dikkat edin.
8. **Dış laboratuvar doğrulaması:** Çekirdek analitik testlerle (`cargo test -p df-opt --test uncertainty_budget`) doğrulanmıştır; ancak gerçek laboratuvar dedektör belirsizlik bütçelerine karşı dış doğrulama **ÖLÇÜLMEDİ**.
