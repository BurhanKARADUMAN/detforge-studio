# Kart Simülasyonu — Kullanım Kılavuzu (`df-pcb::sim`)

Bu sayfa **PCB Tasarımı** sekmesindeki **Simülasyon** panelini ve sunucu uç noktalarını (`/api/pcb/sim/*`) anlatır: besleme hattında gerilim düşümü, kararlı durum kart sıcaklığı, güç ağacı, SiPM çalışma noktası / darbe / CTR etkisi ve yeniden çözülerek doğrulanan tasarım önerileri.

> **Doğrulama durumu:** Tüm çıktılar sayısal hesaptır; **ölçümle doğrulanmadı** (termal kamera, ısıl çift, 4 telli gerilim düşümü veya tezgâh SiPM CTR ölçümüyle karşılaştırma: **ÖLÇÜLMEDİ**). Zamanlama modeli KS.1, KS.4, KS.6 ve KS.9 kör sınamalarında **KALDI (FAIL)**; küçük kristallerde CTR değerleri çoğunlukla iyimserdir.

İlgili sayfalar: [PCB Editörü](pcb-editor.md) · [PCB tasarım motoru](pcb.md) · [English](en/pcb-simulation.md)

---

## 1. Hızlı bakış ve beş sekme

Editör üst çubuğundaki **Simülasyon** düğmesi sağda beş sekmeli paneli açar. Girdiler belge içinde `simulation` alanında saklanır, kartla birlikte kaydedilir ve `Ctrl+Z` / `Ctrl+Y` ile geri alınır.

| Sekme | Sunucu uç noktası | Hesapladıkları |
|---|---|---|
| **Düşüm** | `POST /api/pcb/sim/dc` | Besleme veya dönüş hattında gerilim düşümü (`mV`), yük gerilimi (`V`), bakır kaybı (`W`), akım yoğunluğu (`A/mm²`, tepe ve %99 dilim), via akımları, 2B/3B renk haritası |
| **Isı** | `POST /api/pcb/sim/thermal` | Kararlı durum kart sıcaklığı (en küçük / ortalama / en yüksek), parça altı ve jonksiyon sıcaklığı (`θ_JB` verilirse), isteğe bağlı kuplajlı DC bakır kaybı, enerji dengesi hatası, 2B/3B sıcaklık haritası |
| **Güç ağacı** | `POST /api/pcb/sim/power-tree` | Kaynak, düzenleyici (LDO, Buck, Boost, Buck-Boost) ve yüklerin gerilimi, akımı, kaybı, sistem verimi, akım / dropout / gerilim sınırı aşımları |
| **SiPM** | `POST /api/pcb/sim/detector` | Isı, besleme düşümü ve giriş hattı parazitlerinin kırılma gerilimi, aşırı gerilim, kazanç, PDE, karanlık sayım, enerji tepesi ve CTR üzerindeki ayrı ayrı ve toplam etkisi |
| **Öneriler** | `POST /api/pcb/sim/advice` | Kart veya güç ağacının kopyasında uygulanıp aynı ızgara adımıyla yeniden çözülen, korunumu ve DRC kapısını geçen, ölçütü kesin iyileştiren öneriler |

Kaynaklı taşınım katsayısı aralıkları `GET /api/pcb/sim/references` uç noktasından gelir.

### Girdi kuralları, haritalar ve eskime

- **Sıfır uydurma varsayılan:** Tüm girdi alanları boş başlar. Eksik girdi olduğunda sunucu `422` ve `eksik girdi: <alan>` ile hangi alanın eksik olduğunu bildirir; yerine sayı koymaz.
- **Tek değer veya aralık:** Sayısal girdiler tek değer (`0.05`, `0,05`) veya aralık (`0.03..0.05`) olabilir. Aralık girildiğinde çözücü köşe birleşimlerinde çalışır ve sonuç aralığını yazar.
- **2B ve 3B harita:** Hesaptan sonra **Harita** menüsünden *Gerilim*, *Akım yoğunluğu* veya *Sıcaklık* seçilebilir. Harita başlığı aralık girdisinde hangi ucun gösterildiğini (ör. *en sıcak durum, h alt sınırı*) yazar; birden çok ısıl durum çözüldüğünde **En sıcak / En soğuk** seçimiyle iki uç karşılaştırılabilir. **Saydamlık** ayarıyla (ısı haritasında varsayılan `%65`) harita açıkken bakır izler görünür ve seçilebilir kalır. İmleç kart üzerindeyken çözülen değer hem imlecin yanında hem renk ölçeğinde görünür. **Önizleme** (`Alt+3`) açıkken aynı harita gerçekçi 2B görünümde ve 3B kartın `F.Cu` (üst) / `B.Cu` (alt) yüzlerinde gösterilir; parçalar haritayı örtmemek için yarı saydam çizilir.
- **Eskime (`ESKİDİ`):** Bir girdi veya kart geometrisi değiştiğinde mevcut sonuç ve renk haritası **ESKİDİ** olarak işaretlenir, eskimiş önerinin **Uygula** düğmesi kilitlenir. Yeniden hesaplayarak veya `Ctrl+Z` ile önceki duruma dönerek sonuç yeniden geçerli olur.

---

## 2. Fizik modelleri ve denklemler

### 2.1 DC gerilim düşümü (`sim::dc`)

Her bakır katmanı, izlerin, pedlerin ve doldurulmuş bakır alanların gerçek geometrisinden kurulan iki boyutlu iletken bir levha olarak ayrıklaştırılır. Bakır öz direnci sıcaklığa doğrusal bağlıdır:

$$\rho(T) = \rho_{20}\bigl[1 + \alpha (T - 20\,^\circ\text{C})\bigr], \qquad \alpha = 0{,}00393\;\text{K}^{-1} \quad (T \ge -200\,^\circ\text{C})$$

Via ve kaplı delik kovanları katman orta düzlemleri arasında toplu silindirik kaplama direnci olarak bağlanır:

$$R_{\text{via}} = \frac{L}{\sigma \, \pi \, t_{\text{kap}} (d_{\text{delik}} - t_{\text{kap}})}, \qquad t_{\text{kap}} \le \frac{d_{\text{delik}}}{2}$$

Her çözüm akım korunumunu (`current_balance_rel`), güç korunumunu (`power_balance_rel`) ve iki kat kaba ızgaraya göre göreli değişimi (`coarse_grid_change_rel`) raporlar.

### 2.2 Kararlı durum ısıl çözücü ve DC–ısıl kuplaj (`sim::thermal`)

Katmanlı levha sonlu hacim modeli her bakır katmanında yerel düzlem içi ısıl iletkenliği bakır kaplama oranı $f_{\text{Cu}}$ ve payına düşen yalıtkan (FR-4) kalınlığıyla birleştirir:

$$k_{\text{levha}} = f_{\text{Cu}} \, k_{\text{Cu}} \, t_{\text{Cu}} + k_{\text{diel},xy} \, t_{\text{diel}}$$

Katmanlar arası (z yönü) ısı iletimi yalıtkan kalınlığı ve kaplı via / delik bakır kovanları üzerinden kurulur. Dış yüzeylerden ısı kaybı taşınım ve doğrusal olmayan Stefan–Boltzmann ışınımıyla hesaplanır ($\sigma = 5{,}670374419 \times 10^{-8}\;\text{W}/(\text{m}^2\text{K}^4)$, CODATA 2018):

$$q''_{\text{yüzey}} = h (T - T_{\text{ortam}}) + \varepsilon \sigma \bigl(T_K^4 - T_{\text{ortam},K}^4\bigr)$$

- **Kaynaklı taşınım aralıkları (`GET /api/pcb/sim/references`):**
  - Gazlarda doğal taşınım: `2..25 W/(m²·K)`
  - Gazlarda zorlanmış taşınım: `25..250 W/(m²·K)`
  - Kaynak: Bergman, Lavine, Incropera & DeWitt, *Fundamentals of Heat and Mass Transfer*, 7. baskı, Tablo 1.1.
- **Jonksiyon sıcaklığı:** Parça için veri sayfası $\theta_{JB}$ girilirse $T_j = T_{\text{kart}} + P \, \theta_{JB}$ hesaplanır.
- **Çift yönlü DC–ısıl kuplaj (`dc_nets`):** Besleme hatlarının bakır Joule kaybı katmanlara bırakılır ve çözülen yerel sıcaklık $\rho(T)$ üzerinden DC çözücüsüne geri beslenir; sabit nokta yakınsama ölçütü $\Delta T \le 10^{-4}\;\text{K}$ ve göreli bakır gücü değişimi $\le 10^{-6}$'dır (ısıl kaçış $T > 500\,^\circ\text{C}$ veya 50 yinelemede yakınsamazsa hata döner).

### 2.3 Güç ağacı (`sim::power_tree`)

- **LDO (doğrusal):** $I_{\text{giriş}} = I_{\text{çıkış}} + I_q$, $P_{\text{kayıp}} = (V_{\text{giriş}} - V_{\text{çıkış}}) I_{\text{çıkış}} + V_{\text{giriş}} I_q$, dropout payı $V_{\text{giriş}} - V_{\text{çıkış}} - V_{\text{dropout}}$.
- **Anahtarlamalı (Buck, Boost, Buck-Boost):** $I_{\text{giriş}} = \frac{V_{\text{çıkış}} I_{\text{çıkış}}}{\eta V_{\text{giriş}}} + I_q$, $P_{\text{kayıp}} = V_{\text{giriş}} I_{\text{giriş}} - V_{\text{çıkış}} I_{\text{çıkış}}$.
- Her köşe çözümünde düğüm akım korunumu ve küresel güç dengesi ($P_{\text{kaynak}} = P_{\text{yük}} + P_{\text{düz}} + P_{\text{hat}}$) denetlenir.

### 2.4 SiPM ve dedektör zincirine etki (`sim::detector`, `sim::detector_chain`)

İkinci bir SiPM modeli kurulmaz; mevcut `/api/chain/v1` ve `/api/run` uç noktaları kartın oluşturduğu çalışma noktasında yeniden çağrılır:

$$V_{\text{ov}} = V_{\text{bias}} - V_{\text{kayıp}} - V_{\text{br}}(T_0) - k_{V_{\text{br}}} (T_{\text{SiPM}} - T_0)$$

Katkılar ayrı ayrı (**Yalnız ısı**, **Yalnız düşüm**, **Yalnız parazit**) ve birlikte (**Açık katkıların hepsi**) kartsız zincirle karşılaştırılır. `breakdown_coeff` ($dV_{\text{br}}/dT$) ve `dark_rate_doubling_k` boş bırakılırsa katalog değerleri kullanılır; katalogda yoksa karanlık sayım hesaplanmaz (`missing` listesinde bildirilir).

### 2.5 Yeniden çözülerek doğrulanan öneriler (`sim::advice`)

Her aday değişiklik kartın veya güç ağacının bir kopyasına uygulanır, bakır dolgular başlangıçla aynı ayarla yenilenir, belge doğrulamasından ve hata-hata DRC kapısından geçirilir, **başlangıçla aynı ızgara adımında** yeniden çözülür ve akım/enerji korunumu denetlenir. Yalnız hedef ölçütü kesin iyileştiren ve yeni DRC hatası üretmeyen (ya da mevcut hatayı büyütmeyen) öneriler gösterilir:

- **DC:** iz genişletme (`WidenTracks`), en çok kayıp yapan via yanına paralel via (`AddParallelVias`), 2 oz (`0,070 mm`) bakır kalınlığı (`IncreaseCopperThickness`).
- **Isı:** en sıcak parça altına ısıl via dizisi (`AddThermalVias`, yalnız `via_plating_mm` girildiyse), en düşük kaplamalı katmana bakır dolgu (`AddCopperPour`), 2 oz bakır (`IncreaseCopperThickness`).
- **Güç ağacı:** LDO yerine kullanıcı kaynaklı verim/dropout/$I_q$ ile Buck (`ReplaceLdoWithBuck`, kaynak belirtilmeden denenmez). Her LDO → Buck önerisinde anahtarlamalı düzenleyicinin çıkış dalgalanması ve gürültüsünün SiPM beslemesini ve zamanlamayı bozabileceği uyarısı ile gürültü etkisinin hesaplanmadığı (`ÖLÇÜLMEDİ`) belirtilir; hat bir SiPM ya da ön yükselteci besliyorsa öneri ayrıca **yalnız kayıp açısından** diye işaretlenir.

> Öneri kartındaki önce/sonra değerleri başlangıç ızgara adımında çözülür. **Uygula** sonrası panelde yeni bir hesap koşulduğunda çözücü güncellenmiş kart için otomatik ızgara adımı seçer; bu yüzden sonuçta küçük bir ağ adımı farkı görülebilir.

---

## 3. Uçtan uca örnek akış (SiPM + TIA kartı)

Aşağıdaki akış `tools/playwright_sim_e2e.py` kabul testiyle tarayıcıda canlı çalıştırılır; aşağıdaki tabloda listelenen DC, güç ağacı, ısı ve SiPM çalışma noktası çıktıları (`V_br`, `V_ov`, `gain`, `q_1pe`, `PDE`, `DCR`) `tools/sim_independent_check.py` içindeki bağımsız saf Python çözücüyle önceden yazılı toleranslar içinde karşılaştırılır (kullanılan girdiler temsilîdir, ölçüm değildir). Zamanlama (`ctr_leading_edge_ps`, `ctr_cfd_ps`) ve enerji tepesi (`energy_peak_mv`) çıktılarının bağımsız Python karşılaştırması **ÖLÇÜLMEDİ**; bu büyüklükler testte yalnızca öneri sonrası beklenen yönde iyileşme (yön kontrolü) açısından sınanır:

1. Yerleşik 2 katmanlı SiPM + TIA taşıyıcısına `D_SIPM` yakınına sıcak bir LDO düzenleyici (`U_REG`, `5 V → 1,8 V`, `0,22 A`, `max_current_a = 0,5 A`, kayıp `0,729 W`) ve aynı `0,22 A` akımını `U_REG.1` üzerinden taşıyan ince (`0,15 mm`) bir besleme izi (`V_SUP_THIN` → `TP_SUP.1`, 0 DRC hatası) eklenir. Böylece güç ağacı, DC düşüm ve kuplajlı ısı çözümü aynı fiziksel çalışma noktasında (`1,8 V / 0,22 A`) çalışır.
2. **Düşüm** sekmesinde ince besleme izindeki gerilim düşümü ve gerilim haritası görülür.
3. **Güç ağacı** sekmesinde LDO kaybı (`0,729 W`) hesaplanır; **Isı** sekmesinde `U_REG`, `X_TIA` ve kuplajlı `V_SUP_THIN` bakır kaybıyla sıcak nokta haritası çözülür.
4. **SiPM** sekmesinde `D_SIPM.K` pedi sıcaklığı, kuplajlı `V_SUP_THIN` (`TP_SUP.1`) düşümü ve `det_in` parazitleri birleştirilerek kazanç düşüşü, PDE kaybı, karanlık sayım artışı ve CTR bozulması okunur. *(Senaryo varsayımı: `V_SUP_THIN` kartta SiPM ön gerilim devresine elektriksel olarak bağlı değildir, `TP_SUP` yalnızca bir test pedidir; düşümün `supply` rolüyle `V_ov`'dan çıkarılması elle yapılan bir eşlemedir.)*
5. **Öneriler** sekmesinde doğrulanan iz genişletme, ısıl iyileştirme (bakır dolgu / ısıl via / 2 oz) ve LDO → Buck önerileri (`0,729 W → 0,059 W`) **Uygula** ile karta/güç ağacına uygulanır; yeni Buck kaybı ısı sekmesine yazılır.
6. Yeniden hesaplandığında üç büyüklük de doğru yönde değişir: besleme düşümü düşer, sıcak nokta ve SiPM sıcaklığı soğur, SiPM aşırı gerilimi / kazancı / PDE'si toparlanır ve CTR iyileşir.

### Bağımsız Python çözücüsüyle karşılaştırma toleransları (önceden yazılı)

| Alan | Karşılaştırılan büyüklük | Tolerans |
|---|---|---|
| DC | `drop_mv`, `copper_power_w`, genişletme oranı `after/before` | bağıl hata `<= %5,0` |
| DC | `p99_density_a_mm2` (bağımsız 2B sonlu hacim akım yoğunluğu) | bağıl hata `<= %10,0` |
| DC (bağımsız çözücü öz-denetimi) | Doğrusal kalan `||b - Ax|| / ||b||` ve kaynak yüzü akım dengesi | `<= 1e-10` ve `<= 1e-6` |
| Güç ağacı | Kayıp, giriş akımı, verim, jonksiyon sıcaklığı | bağıl hata `<= 1e-6` |
| Isı | Ortalama sıcaklık artışı $T_{\text{ort}} - T_{\text{ortam}}$ | bağıl hata `<= %5,0` |
| Isı | Tepe / parça / `D_SIPM.K` pedi sıcaklık artışı | bağıl hata `<= %8,0` |
| Isı | Kuplajlı bakır gücü `copper_power_w` | bağıl hata `<= %6,0` |
| SiPM | Doğrudan çalışma noktası tutarlılığı (`V_br`, `V_ov`, `gain`, `q_1pe`, `PDE`, `DCR`) | bağıl hata `<= 1e-6` |
| SiPM | Bağımsız Python ısı + DC sonuçlarıyla uçtan uca `V_br` / (`V_ov`, `gain`, `PDE`) | bağıl hata `<= %0,5` / `<= %4,0` |
| SiPM zamanlama ve enerji | `ctr_leading_edge_ps`, `ctr_cfd_ps`, `energy_peak_mv` | Bağımsız karşılaştırma: **ÖLÇÜLMEDİ** (yalnız yön kontrolü) |

---

## 4. Varsayımlar listesi

Her çözüm yanıtı kullandığı varsayımları `assumptions` listesinde açıkça döndürür:

- **DC:** Tek başına DC çözümünde bakır sıcaklığı tüm nette aynıdır (uzamsal sıcaklık değişimi yalnız ısıl çözücüyle kuplajda vardır); seçilen kaynak/yük pedleri eş potansiyeldir (lehim ve bacak direnci sıfır); konnektör, kablo, temas ve seri bileşen dirençleri hesap dışıdır; via kovanında delik içi dolgu yoktur.
- **Isı:** Kararlı durum (geçici ısınma yoktur); parça gücü ayak izinin avlu alanına (yoksa pedlerin sınır kutusuna) düzgün dağıtılır; sabit sıcaklık atanmamış kart kenarları yalıtımlıdır (kenar ısı kaybı yok); dış lehim maskesinin ince ısıl direnci ihmal edilir; hava ve ışınım çevresi aynı `ambient_c` sıcaklığındadır; aralık sonuçları birlikte seçilen girdi uçlarının uç değerleridir (ısı iletkenliği ve kaplama açısından kesin küresel sınır değildir).
- **Güç ağacı:** Durağan DC modelidir (anahtarlama dalgalanması, kalkış/inrush akımı ve dinamik yük basamağı modellenmez); hat düşümü girilmezse `0 mV` sayılır; 8'den fazla etkin aralık boyutunda köşeler eksen gruplarıyla çözülür (kesin sınır garantisi yoktur, uyarı verilir).
- **SiPM:** Tüm algılayıcı aktif yüzeyinde tek bir sıcaklık alınır; doğrudan sıcaklık etkisi açıkken zincirde tek sıcaklık olduğundan ön yükselteç geri besleme direnci de SiPM sıcaklığında sayılır; besleme kaybı kullanıcının seçtiği net/yük pedinden elle eşlenir (kart netlistinde SiPM ön gerilim pinine elektriksel süreklilik denetlenmez — SM.6 kabul senaryosunda da `V_SUP_THIN` / `TP_SUP` yalıtık test pedi bu varsayımla `V_ov`'dan çıkarılır) ve durağandır (karanlık sayım artışının besleme düşümüne geri beslemesi yoktur); parazitler zincirde yalnız darbe biçimini ve zamanlamayı değiştirir (enerji tepesi, kazanç ve gürültü değişmez); `pde_saturation_voltage_v` doğrulanmamış model parametresidir.
- **Sıcaklıkla modellenmeyenler (`ÖLÇÜLMEDİ`):** Kristal ışık verimi, sönüm direnci (`R_q`), SPTR ve darbe zaman sabitlerinin sıcaklıkla değişimi modelde yoktur.

---

## 5. Sınırlar ve güvenilmeyecek durumlar

- **Fiziksel ölçüm doğrulaması:** **ÖLÇÜLMEDİ.** Gerçek kart, termal görüntüleme veya tezgâh SiPM ölçümü yerine geçmez.
- **Zamanlama / CTR:** KS.1, KS.4, KS.6 ve KS.9 kör zamanlama sınamaları **KALDI (FAIL)**; küçük kristallerde CTR çoğunlukla iyimserdir. Zincirdeki CTR karanlık sayımı içermez. Monte Carlo istatistik belirsizliğinden (`ctr_*_stat`, `energy_peak_stat`) küçük farklar fiziksel etki olarak okunmamalıdır.
- **Akım yoğunluğu tekilliği:** Keskin 90° iç bakır köşelerinde `max_density_a_mm2` ızgara inceldikçe büyür; karar için `p99_density_a_mm2` değerine ve `coarse_grid_change_rel` duyarlılığına bakın.
- **Taşınım katsayısı belirsizliği:** $h$ kartın duruşuna, kutuya ve hava akışına çok duyarlıdır. Tek bir varsayılan sayı yerine kaynaklı aralık kullanın (panel tek sayı verildiğinde uyarır).
- **3B harita görünümü:** 3B kartta yalnız dış katmanlar (`F.Cu` üst, `B.Cu` alt) gösterilir; 4 katmanlı kartların iç katmanları 2B editördeki katman seçicisinden incelenir.
- **Pil ömrü girdisi:** Çok durumlu görev çevrimiyle pil ömrü hesabı hem `POST /api/pcb/sim/power-tree` API'sinde hem Güç ağacı sekmesindeki *Pil kaynağı (ömür hesabı)* seçeneğiyle kullanılabilir; kapasite, kullanılabilir oran ve görev profili kullanıcıdan alınır (varsayılan üretilmez).
- **Kodda zorlanan çözücü ve bellek sınırları:**
  - DC: `MAX_GRID_NODES = 1 800 000` (otomatik hedef `250 000`), `MAX_TERMINALS = 500`, `grid_pitch_mm ∈ [0,001; 5,0] mm`, `temperature_c ∈ [-60; 200] °C`.
  - Isı: `MAX_THERMAL_NODES = 1 200 000` (otomatik hedef `60 000`), bellek tavanı `<= 500 MB`, `MAX_PARTS_INPUT = 2 000`, `grid_pitch_mm ∈ [0,05; 10,0] mm`, ısıl kaçış kesmesi `T > 500 °C`, en çok `50` Picard yinelemesi.
  - Güç ağacı: `MAX_POWER_NODES = 1 000`, `MAX_DUTY_STATES = 256`, tam köşe taraması en çok `8` aralık boyutu.
  - SiPM zinciri: algılayıcı sıcaklığı `200..350 K` (`-73,15..+76,85 °C`), pozitif aşırı gerilim (`V_ov > 0`) zorunludur.
  - Öneriler: en çok `24` aday (varsayılan `12`), sırayla çözülür (`<= 500 MB`).
