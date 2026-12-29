# TM.15 — zamanlama modelinin kök neden araştırması, kaynak denetimi ve bağımsız hesap (POST-HOC)

**Durum:** POST-HOC tanı araştırmasıdır; doğrulama **değildir**. KS.1, KS.4 ve KS.6 mühürleri açıktır ve üç kör sınama **FAIL** kalır. Bu görevde **aday koşusu yapılmadı** ve model kodu (`crates/df-optics/src`, `crates/df-engine-lod0/src`) **değişmedi**. Koşudan önce sabitlenen aday listesi ve ölçütler `validation/tm15/criteria_tm15.json` içindedir.

**Kaynak ve ölçüm dürüstlüğü:**
- **[BİRİNCİL]** = asıl açık erişimli tam metin yerel dosyada okundu ve sayı/alıntı bizzat doğrulandı (`.agent/tm15/kaynak/gundacker2020.txt`, `gundacker_sekil8.png`, `gundacker_sekil17.png`, `2101.02952.txt`, `2305.14855.txt`, `1606.05186.txt`, `2608.19156.txt`, `1501.04233.txt`, `2608.05824.txt`; `.agent/tm14/dl/2510.05461.txt`).
- **[ARAMA ÖZETİ — DOĞRULANMADI]** = yalnızca `search_web` özetinden geldi, asıl metin açılamadı; bu sayılar `criteria_tm15.json` içinde `sourced: false` işaretlenir ve tam metin doğrulanmadan model önerisine giremez.
- **ÖLÇÜLMEDİ:** Bu oturumda kabuk komutu çalıştırma yasak olduğundan (1) Şekil 17'nin tam SPTR = 0–200 ps aralığı için `bagimsiz_tm15.py` ile yeni MC taraması, (2) `verify_dfpub.py` kapı betiği çalıştırılmadı. DZ.TM.15'te `bagimsiz_tm15.py` aynı tohumla yeniden koşuldu: beş noktanın ve sınır denetimlerinin sayıları birebir aynı çıktı, yalnız yazar girdileri bölümü P8 (reçinesiz) ve P7 (reçineli) diye ikiye ayrıldı.

---

## Yönetici özeti — 4 ana bulgu

1. **Sınanan beş noktada (P7, P10, P11, S2, S3) bağımsız hesap DetForge ile yaklaşık %2 düzeyinde uyumlu.** DetForge kodunu ve ışın izleme tablolarını hiç kullanmayan `validation/tm15/bagimsiz_tm15.py` (`bagimsiz_tm15.json`), P7, P10, P11, S2 ve S3'te DetForge CTR'lerini **%2 içinde** (oran 0,981–1,020), ortalama ışık toplamayı (LCE) **%0,6 içinde** (0,994–1,001) ve çıplak kristal kapalı biçim sınır durumlarını **%0,15 içinde** verdi. Bu, sınanan noktalarda %2'den büyük bir uygulama hatasına karşı kanıttır; kodun hatasız olduğunun kanıtı **değildir**: iki hesap aynı TM.12 `published` girdilerini ve aynı fizik modelini kullanır, öteki noktalar ve seçenekler (pencere türleri, çapraz konuşma, KS.6) bu hesapla sınanmadı. Bu beş noktadaki ölçüm sapması (−%20..+%6) için ortak model ve/veya girdiler daha olası kaynaktır.
2. **İki ayrı hata üst üste binmiş durumda (iki yönlü sapmanın kökü).**
   - **Uzun kristal (20 mm) kötümserliği (+%5–7):** TM.12'de ikinci elden alınan optik temaslı Teflon (`ContactWrap`, $n_w = 1,37$) yan duvardaki tam iç yansıma (TIR) kritik açısını $33,3^\circ$'den $48,8^\circ$'ye çıkararak 20 mm çubukta ışık kılavuzluğunu kırıyor. Bu model 3 mm'de tuzaklanan ışığı serbest bırakıp LCE'yi **0,789'a şişirirken**, 20 mm'de LCE'yi düşürüp derinlikle %57 değişmesine yol açıyor ve DOI zamanlamasını (analitik 49 ps yerine 69 ps) yapay olarak büyütüyor. `runs_tm12.json` verisi, fiziksel hava aralıklı Teflon'un ($n_w = 1,0$, $\sigma = 0\text{–}0,05\text{ rad}$) P11'i **104,6 → 88,8–92,8 ps** (−%11..−%15) indirip iki yönlü hatayı **tek yönlüye** çevirdiğini zaten gösteriyor. Ayrıca `gauss_fit` tanımı 20 mm'yi −%2,5 daha indiriyor (TM.14).
   - **Kısa kristal (3 mm) iyimserliği (−%13–15) ve P7/P8 düzeltmesi:** Gundacker 2020 tam metninden **Şekil 8'in P8 (reçinesiz NUV-HD, 58 ps, bare + Meltmount ×1,1 LTE kazancı → 0,726)**, **Şekil 17'nin ise reçineli NUV-HD (P7 ailesi, 63 ps, ×1,1 kazançsız → 0,66)** olduğu doğrulandı. P7 (63 ps) ile P8 (58 ps) arasındaki **+5 ps (+%8,6)** fark doğrudan reçine penceresinden geliyor; modelimiz ise P1–P7'yi penceresiz ve $n = 1,582$ tam örtmeli sayıyor.
3. **Şekil 17 (SPTR = 0–200 ps) eğim ve yükseklik ayrıştırması.** $\text{CTR}^2$ vs $\text{SPTR}$ eğimi ($\Delta\text{CTR}^2/\Delta\text{SPTR}$, 70–200 ps): Denklem 2 (LTE=0,726) **19,0 ps**, Denklem 2 (LTE=0,66) **20,9 ps**, bizim model (LTE=0,789) **22,6 ps**; oysa yazarların Şekil 17 Dijital MLH eğimi **26,2 ps**, Analog HF eğimi **25,7 ps**, KS.1 ölçüm eğimi (P7→P1: **24,7 ps**, P7→P3: **28,8 ps**). LTE 0,789'dan 0,66'ya inerse eğim, **koşu değil doğrusal ölçekleme varsayımıyla**, $22,6 \times (0,789/0,66) = 27,0\text{ ps}$ olur; bu Şekil 17 bandındadır. Ancak aynı LTE = 0,66 ile Denklem 2 yalnız 20,9 ps verir: LTE farkı eğime **katkı adayıdır**, tek başına açıkladığı gösterilmemiştir. Şekil 17 noktaları ±2 ps gözle okumadır (**VARSAYIM**); eğim belirsizliği yaklaşık ±3 ps'dir. Buna karşılık Şekil 17'de Analog HF ile Dijital MLH arasındaki sabit karesel fark ($\sqrt{\text{Analog}^2-\text{Dijital}^2} = 25\text{–}38\text{ ps}$) bizim analog zincirdekinden (11–17 ps) büyüktür; aday kaynakları %30 ek dalgalanmalı 7 Cherenkov fotonu, yüksek geçiren undershoot, 20 GS/s örnekleme ve (ölçümde) yüksek aşırı gerilimde çapraz konuşmadır.
4. **Doğrulanmış iki girdi uyumsuzluğu daha bulundu.**
   - **P9 (LYSO:Ce):** Gundacker 2020 Tablo 6 dipnot b'ye göre yükselme tek 68 ps değil, **iki bileşenli: $8 \pm 8\text{ ps}$ (%83±6) + $304 \pm 120\text{ ps}$ (%17±6)**. Bu yüzden P9 modelde yapay yavaş (−%5,4) kalıp öteki 3 mm noktalarından (−%15..−%18) kopuyordu.
   - **Gerçek aşırı gerilimler:** Gundacker 2020 Tablo 1'de SiPM'ler **$V_{\text{OV}} = 7,6\text{–}11,9\text{ V}$** gibi çok yüksek aşırı gerilimlerde çalıştırılıyor; TM.14'te kullanılan Otte 2017 çapraz konuşma değerleri (%6 S13360, %23 30 µm NUV-HD) çok daha düşük gerilimlere (3–6,5 V) aittir ve alt sınırdır.

---

## Soru 1 — Yazarların benzetimi (Gundacker 2020 tam metin vs DetForge)

Kaynak: S. Gundacker ve ark., *Phys. Med. Biol.* **65** (2020) 025001, DOI `10.1088/1361-6560/ab63b4` (CC BY 3.0), yerel tam metin `.agent/tm15/kaynak/gundacker2020.txt` ve şekiller `gundacker_sekil8.png`, `gundacker_sekil17.png` **[BİRİNCİL]**.

### 1.1 Girdi karşılaştırma tablosu (satır satır)

| Girdi / yöntem | Yazarlar (Gundacker 2020) **[BİRİNCİL]** | Birebir alıntı ve yer | Bizde (DetForge TM.12/14 tabanı) | Fark ve etki |
|---|---|---|---|---|
| Karşılaştırılan ölçüm | Şek. 8: **FBK NUV-HD no resin** (P8, 58 ps, 3 mm; P11, 98 ps, 20 mm). Şek. 17: **FBK NUV-HD with resin window** (P7 ailesi, 63 ps) | *"coupling of the crystal to the bare SiPM with the high refractive index glue (Meltmount n=1.582) into account, leading to an additional gain of ~1.1"* (Böl. 4.2, s. 9); *"FBK NUV-HD 40 µm with resin window"* (Şek. 17 altyazısı, s. 17) | P7–P11'in hepsi reçinesiz / penceresiz, $n_c = 1,582$ tam örtme | TM.13–14'te Şek. 8 yanlışlıkla P7 (63 ps) ile eşleştirilmişti. P7 vs P8 ölçülen farkı **+5 ps (+%8,6)** |
| İç ışık verimi (ILY) | LSO:Ce:0,4%Ca **32,0**, 0,2%Ca **39,2**, LYSO:Ce **41,1** ph/keV (±%10) | *"ILY errors are in the range of 10%"* (Tablo 3, s. 3; Tablo 6, s. 15) | Aynı (32000, 39200, 41100 ph/MeV) | Fark yok |
| Sintilasyon kinetiği | 0,4%Ca: $10\pm10\text{ ps}$, 7,5 ns (%5) + 32,4 ns (%95), $\tau_{\text{eff}} = 27,8\text{ ns}$. 0,2%Ca: $9\pm9\text{ ps}$, 10,8 ns (%5) + 35,0 ns (%95), $\tau_{\text{eff}} = 31,5\text{ ns}$. **LYSO:Ce:** 8±8 ps (%83±6) + 304±120 ps (%17±6); 21,5 ns (%13) + 43,8 ns (%87) | *"More precise: (8 ± 8) ps with (83 ± 6)% and (304 ± 120) ps with (17 ± 6)% (Gundacker et al 2018)."* (Tablo 6 dipnot b, s. 15; Böl. 5.6, s. 16–17) | 0,4%Ca ve 0,2%Ca aynı; **LYSO:Ce (P9) tek yükselme 68 ps** | P9'da tek 68 ps yapay olarak yavaş; iki bileşenli yükselme P9'u öteki 3 mm noktalarıyla hizalar |
| Yayım ağırlıklı PDE | NUV-HD LSO için **%59** (±%5, Tablo 4); Cherenkov (390–750 nm) için **%42** | *"weighted with the LSO:Ce:Ca emission spectra ... gives a value of 59%"* (Böl. 4.2, s. 9); *"Errors for the PDE weighted ... are in the range of 5%"* (Tablo 4, s. 10) | Tablo 4 değerleri aynı (0,59 vb.) | Fark yok |
| Işık toplama (LTE) | Geant4 (3×3×3, Teflon, $n_c = 1,42$): **0,66** ($n_c = 1$: 0,46, "yaklaşık/yol gösterici"); bare SiPM + Meltmount: $0,66 \times 1,1 = \mathbf{0,726}$ (Böl. 5.6: **%73**, $\text{LTE}\cdot\text{PDE}=0,43$) | *"LTE of the crystal which is 73% in the case of a 2×2×3 mm³ LSO:Ce:Ca ... (including the gain from the direct coupling to the FBK SiPM without resin) ... LTE·PDE = 0.43"* (Böl. 5.6, s. 16; Tablo 3, s. 3) | 3 mm Meltmount (`ContactWrap` $n_w=1,37$): **0,789**; 20 mm: **0,446** (derinlik ağırlıklı 0,424) | Bizde 3 mm LTE bare değerden +%8,7, reçineli 0,66'dan **+%19,5 yüksek** |
| Optik ışın izleme | SLitrani: tam Teflon sarım, kusurlu yüzey parlatması ve soğurma dahil (Knapitsch 2012, Gundacker 2014) | *"The optical photon tracking was done by SLitrani, including imperfections of the scintillator, like non-perfect surface polishing and absorption (Knapitsch 2012)."* (Böl. 3.5, s. 7) | `df-optics` `ContactWrap` ($n_w=1,37$, $R=0,98$, $\sigma=0,5^\circ$), $L_{\text{abs}}=300\text{ mm}$, $L_{\text{sc}}=700\text{ mm}$ (ikinci elden) | SLitrani'nin kesin pürüz/temas/soğurma parametreleri 2013/2014 tam metinlerinde okunamadı (**DOĞRULANMADI**) |
| SPTR ve PTS | İçsel SPTR: 42 ps lazer ve elektronik gürültü (28–80 ps) karesel çıkarılmış (NUV-HD: 68±6, no resin: 69±6, MC'de 70 ps). 2×2×3 mm için $\sigma_{\text{SPTR+PTS}} = 39\text{ ps}$ ($\Rightarrow \sigma_{\text{PTS}} = 25,2\text{ ps}$) | *"intrinsic SPTR ... quadratically subtract these additional known terms"* (Böl. 4.1, s. 8); *"SPTR+PTS is reasonably well described by a Gaussian with 39 ps sigma ... with 70 ps FWHM SPTR."* (Böl. 5.6, s. 16) | Tablo 4 içsel SPTR (Gauss $\sigma = \text{FWHM}/2,3548$) + ışın izleme geçiş histogramı (%10/50/90: 11/43/274 ps) | Tanım uyumlu; SPTR üstel kuyruğu her ikisinde de yok (ölçümde EMG uydurması var, Böl. 3.3) |
| Cherenkov (ani foton) | **7 ani foton** (390–750 nm, Geant4), PDE %42 (bare ×1,1), Poisson üstüne **%30 ek genlik dalgalanması** | *"mean value of 7 Cherenkov photons in the 390–750 nm range ... additional 30% amplitude fluctuation ... on top of the naturally included Poisson-fluctuation"* (Böl. 3.5, s. 8; Böl. 5.2, s. 12) | Tabanda **yok** (TM.14'te 10,6 foton, %30 ek dalgalanmasız denendi) | Yazarlar s. 17'de Cherenkov+sintilasyon karışımının CTR'yi **kötüleştirdiğini** yazar (`bagimsiz_tm15.json`'da +%3,2) |
| SPAD darbesi ve elektronik | Çoklu üstel + yüksek geçiren uzun **undershoot** + **1,5 GHz** 1. derece Butterworth + $\text{SPAD}_{\text{rise}} = \mathbf{400\text{ ps}}$; ölçülen %10–90 ≈ 700 ps, $dV/dt = 90\text{ mV/ns}$, 40 mV/SPAD, gürültü **1,07 mV rms**; osiloskop 3,5 GHz, 40 GS/s (4 kanalda **20 GS/s = 50 ps**) | *"long undershooting tail caused by the high-pass filter ... butterworth low pass filter of first order with a cut-off frequency of 1.5 GHz ... SPAD rise = 400 ps."* (Böl. 3.5, s. 7); *"40 Gs/s (using four channels this reduces to 20 Gs/s, i.e. 50 ps binning)"* (Böl. 3.2, s. 5) | Tek hücre $\tau_r=200\text{ ps}$, $\tau_f=2000\text{ ps}$, 3 GHz 1. derece RC, gürültü 0,031 spe, undershoot yok, 10 ps adım | TM.14 `chain` (400 ps, 1,5 GHz, 0,027 spe) eğimi 88 mV/ns ile tutturdu ama CTR'yi yalnız −%0,3 değiştirdi; undershoot ve 50 ps binning denenmedi |
| Çapraz konuşma | **Benzetimde YOK** | *"For the particular MC simulations in this work we do not include optical crosstalk in the SiPM"* (Böl. 3.5, s. 7) | Tabanda **yok** | Yazarların MC'si çapraz konuşma olmadan 59–60 ps (bare) ve 65 ps (resin) üretiyor |
| Fotopik, eşik ve CTR | $(\mu - 1,5\sigma, \mu + 2\sigma)$; 2–140 mV (0,05–3,5 spe) tarama + $p_1 x^{p_2} + p_3/x^{p_4} + p_5$ eğrisinin minimumu; zaman farkı histogramına **Gauss uydurma** FWHM | *"photopeak selection ... (µ - 1.5σ, µ + 2σ) ... Gaussian fit was performed ... CTRfit = p1 x^p2 + p3/x^p4 + p5"* (Böl. 3.2, s. 5) | Tabanda enerji yayılımı yok, 0,15–24 spe en iyi ızgara noktası, kırpılmış 5σ standart sapma | `gauss_fit` TM.14'te 3 mm'de −%1,1, 20 mm'de −%2,5 verdi |
| 0,4%Ca karşı yüzü | SiPM'e karşı $2\times2\text{ mm}^2$ yüz **CİLASIZ** (LTE biraz artar); 0,2%Ca tam cilalı | *"0.4%Ca ... 2×2 mm² face opposite to the SiPM was unpolished leading to a slight gain in LTE"* (Böl. 5.6, s. 17) | Tüm yüzler aynı | TM.13'te cilasız karşı yüz 3 mm LTE'yi 0,789 → 0,811 artırıp P7'yi −%1,4 daha iyimser yaptı |
| Gama derinliği (DOI) | 511 keV DOI dahil | *"naturally include effects like the 511 keV gamma depth of interaction (DOI)"* (Böl. 3.5, s. 7) | Üstel DOI ($\mu_{\text{total}}$) + gama uçuş süresi $d/c$ açık | Aynı (çoklu Compton etkileşimi her ikisinde de belirsiz) |

### 1.2 "SPTR = 0" tanımı ve Şekil 17 (yükseklik vs eğim ayrıştırması)

Şekil 17 (`gundacker_sekil17.png`, s. 17) tam Monte Carlo benzetimidir: **FBK NUV-HD 40 µm with resin window**, 7 Cherenkov fotonu (390–750 nm, PDE %42), LSO:Ce:Ca (PDE %59). `SPTR = 0` noktasında yalnız SiPM'in içsel SPTR'si sıfırlanır; optik PTS, DOI, Cherenkov ve (analog eğride) SPAD darbesi, 1,5 GHz süzgeç ve 1,07 mV rms elektronik gürültü açık kalır. Dijital eğri (MLH) elektroniksiz, gürültüsüz, zaman damgalarının ağırlıklı ortalamasıdır (Gundacker ve ark. 2015, *NIM A* **787** 6–11; Bölüm 3.5, s. 8).

Denklem (2) (Vinogradov 2018; Gundacker 2020 Böl. 5.6, s. 16 **[BİRİNCİL]**):
$$\text{CTR}_{\text{analytic}} = 3{,}33 \cdot \sqrt{\frac{\tau_{d,\text{eff}} \cdot \left(1{,}57\,\tau_r + 1{,}13\,\sigma_{\text{SPTR+PTS}}\right)}{\text{PDE} \cdot \text{LTE} \cdot \text{ILY}_{511}}}$$

Büyük SPTR'de ($\text{SPTR} \gg 2{,}355\,\sigma_{\text{PTS}}$), $\text{CTR}^2 \approx \left(\frac{3{,}33^2 \cdot 1{,}13}{2{,}3548}\frac{\tau_{d,\text{eff}}}{N_{\text{det}}}\right)\text{SPTR} + C_0$ olduğundan:
- **Eğim** $\Delta(\text{CTR}^2)/\Delta\text{SPTR}$ yalnız **etkin foton hızına** ($N_{\text{det}}/\tau_{d,\text{eff}}$ ve varsa çarpımsal fazladan gürültü faktörü $F_{\text{ENF}}^{-1}$) bağlıdır;
- **Kesişim / yükseklik** ($C_0$) ise **elektronik gürültü, SPAD darbe şekli, PTS, DOI, ortak saat kayması ve Cherenkov+öncü kenar saçılması** ile belirlenir.

Aşağıda Şekil 17'den gözle okunan (±2 ps) 3 mm ve 20 mm değerleri ile Denklem (2) ($\tau_{d,\text{eff}} = 27{,}8\text{ ns}$, $\tau_r = 10\text{ ps}$, $\text{ILY}_{511} = 16352$, $\text{PDE} = 0{,}59$, $\sigma_{\text{PTS}} = 25{,}2\text{ ps}$) karşılaştırılmaktadır:

| SPTR FWHM [ps] | 3 mm Denk. 2 (LTE=0,726) | 3 mm Denk. 2 (LTE=0,66) | 3 mm Şek. 17 MLH-dijital (gözle ±2) | 3 mm Şek. 17 HF-analog (gözle ±2) | 3 mm $\sqrt{\text{HF}^2 - \text{MLH}^2}$ [ps] | 20 mm Şek. 17 MLH-dijital (gözle ±2) | 20 mm Şek. 17 HF-analog (gözle ±2) |
|---|---|---|---|---|---|---|---|
| 0 | 44,1 | 46,2 | 41 | 56 | 38 | 84 | 99 |
| 40 | 46,9 | 49,2 | 51 | 59 | 30 | 90 | 101 |
| 70 | 51,3 | 53,8 | 59 | 65 | 27 | 97 | 107 |
| 100 | 56,1 | 58,9 | 66 | 71 | 26 | 104 | 113 |
| 140 | 62,5 | 65,6 | 73 | 77 | 24 | 114 | 121 |
| 200 | 71,4 | 74,9 | 83 | 87 | 26 | 122 | 129 |

**Eğim testi ($\Delta\text{CTR}^2/\Delta\text{SPTR}$, 3 mm):**

| Eğri / veri | Aralık [ps] | $\Delta(\text{CTR}^2)/\Delta\text{SPTR}$ [ps] | Yorum |
|---|---|---|---|
| Denklem 2 (bare LTE = 0,726) | 70 → 200 | **19,0** | Şekil 17'nin altında |
| Denklem 2 (reçineli LTE = 0,66) | 70 → 200 | **20,9** | Reçine farkı, Şekil 17 MLH eğimine olan açığın yaklaşık %26'sını kapatır: $(20{,}9-19{,}0)/(26{,}2-19{,}0)$ |
| DetForge tabanı (LTE = 0,789; P7 → P1) | 68 → 135 | **22,6** | P7 → P3 (PDE=0,59 norm): **22,5** |
| **DetForge, LTE = 0,66'ya ölçeklenirse** | 68 → 135 | **27,0** | **VARSAYIM, koşu değil:** $22{,}6 \times (0{,}789/0{,}66)$ doğrusal ölçekleme (eğim ∝ 1/LTE). LTE = 0,66 ile DetForge koşusu **ÖLÇÜLMEDİ** |
| Şekil 17 — Dijital MLH (reçineli) | 70 → 200 | **26,2** | Analog HF ile neredeyse aynı eğim |
| Şekil 17 — Analog HF (reçineli) | 70 → 200 | **25,7** | — |
| KS.1 ölçümü (P7 → P1, PDE = 0,59) | 68 → 135 | **24,7** | P7 → P3 (PDE=0,59 norm): **28,8** |

Şekil 17 satırları ±2 ps gözle okumaya dayanır (**VARSAYIM**: hata iki uçta bağımsız). 70 → 200 ps eğimine yansıması $2\sqrt{(2 \cdot 83)^2+(2 \cdot 59)^2}/130 \approx \pm 3{,}1\text{ ps}$'dir.

**Yorum:**
1. **Eğim (etkin foton sayısı):** Yazarların Şekil 17'si "with resin window" olduğu için LTE'si bizim 0,789 yerine ~0,66 (veya kusurlu yüzey/pencere ile ~0,63–0,66) civarındadır. Bu ~1,20–1,25× ışık farkı eğim farkının bir kısmını açıklayabilir; tek başına yettiği **gösterilmedi**. Lehte: doğrusal ölçekleme 27,0 ps verir. Aleyhte: aynı LTE = 0,66 ile Denklem 2 20,9 ps'de kalır (Şekil 17: 25,7–26,2 ps, gözle okuma ±3 ps) ve KS.1 ölçüm eğimi noktaya göre 24,7–28,8 ps arasında değişir. Ayırt etmek için LTE = 0,66 ile SPTR taraması koşulmalıdır (**ÖLÇÜLMEDİ**). (Ayrıca Gundacker 2015'in ağırlıklı ortalama MLH kestiricisi gerçek CRLB'nin birkaç ps üzerinde olabilir.)
2. **Yükseklik (Analog − Dijital farkı):** Şekil 17'de SPTR = 0'da Dijital MLH **41 ps** iken (bizim reçineli `author_inputs.P7_resin` Fisher'ımız 37,8 ps, yani 3 ps altta; SPTR = 70'te ise 46,3 ps'ye karşı 59 ps, yani LTE = 0,66 dijital eğriyi yeniden **üretmez**; gerçek geçiş kuyruğunun payı **ÖLÇÜLMEDİ**), Analog HF **56 ps** (karesel fark 38 ps; SPTR = 70–200'de 25–28 ps). Bizim analog öncü kenar ise Fisher'dan yalnız **11–17 ps** karesel farkla yukarıda (P7: 50,7 vs 47,8 ps; reçineli yazar girdileriyle SPTR=0: 40,8 vs 37,8 ps). Dolayısıyla analog zincirimizde olmayan ~20–30 ps'lik ek karesel yükseklik farkı (yüksek geçiren undershoot, 50 ps örnekleme, tek hücre genlik dalgalanması ve/veya %30 dalgalanmalı Cherenkov fotonlarının analog eşikle etkileşimi) açıktır.
3. **20 mm kontrolü (Şekil 17 vs Şekil 8):** Şekil 17'de (reçineli) 20 mm Analog HF SPTR=70'te **~107 ps** (Dijital MLH **~97 ps**), Şekil 8'de (reçinesiz, bare ×1,1) Analog HF **~100 ps** (ölçüm **98 ps**). Bizim reçinesiz Meltmount modelimiz ise **104,6 ps** veriyor: yani bizim 20 mm optiğimiz yazarların 20 mm optiğinden **daha kötümser** (Soru 2).
4. **Aynı grubun önceki benzetim makaleleri (2013 JINST 8 P07014, 2014 NIM A 737 92, 2015 NIM A 787 6, 2016 PMB 61 2802, 2019 PMB 64 055012):** Tam metinlere erişilemedi (`search_web` özetleri: SLitrani + MATLAB, 20 mm'de LTE kaybının LTTS'den baskın olduğu ve gama DOI gecikmesinin LTTS'yi kısmen dengelediği, 2015'te analog LED ile dijital MLH'nin yakın olduğu, 2019'da BGA616 + 1,5 GHz RF okuma); SLitrani'nin sayısal soğurma/saçılma/pürüz/undershoot katsayıları tam metinde **DOĞRULANMADI**.

---

## Soru 2 — Uzun kristal neden kötümser? (20 mm vs 3 mm)

### 2.1 Optik malzeme parametreleri ve sınır denetimleri

| Büyüklük | Yayımlanmış bilgi | Kaynak ve doğrulama durumu | Bizde (TM.12/14) | 3 mm / 20 mm etkisi |
|---|---|---|---|---|
| Kırılma indisi $n(420\text{ nm})$ | 1,81–1,82 | `gundacker2020.txt` Tablo 2: 1,82 **[BİRİNCİL]**; Mao, Zhang, Zhu 2008 (*IEEE TNS* **55** 2425) Şek. 4 V-prizma eğrisi, açık Sellmeier katsayısı yok **[ARAMA ÖZETİ — DOĞRULANMADI]** | 1,82 | Aynı |
| Grup indisi $n_g = n - \lambda\,dn/d\lambda$ | ~1,83–1,85 ($n$'nin ~1,01–1,02 katı); standart TOF-PET MC'leri $n=1,82$ kullanır | **[ARAMA ÖZETİ — DOĞRULANMADI]**; TM.14'teki ×1,07 ($n_g \approx 1,95$) kaynaksızdı | 1,82 (faz hızı) | $n_g > n$ 20 mm'yi 3 mm'den çok büyütür (**hatayı artırır**, çözmez) |
| Hacim soğurma ve saçılma boyu | van der Laan ve ark. 2010 (*PMB* **55** 1659): $L_{\text{sc}} \approx 138\text{ mm}$, yüksek kaliteli kristalde $L_{\text{abs}} \gg 1\text{ m}$ | **[ARAMA ÖZETİ — DOĞRULANMADI]** (Gundacker 2020 Tablo 3 bu makaleye atıf yapar) | $L_{\text{abs}} = 300\text{ mm}$, $L_{\text{sc}} = 700\text{ mm}$ (Gundacker 2013 ikinci el — **DOĞRULANMADI**) | $L_{\text{abs}} = 300\text{ mm}$ 20 mm'de uzun yollu fotonları soğurur; $L_{\text{abs}} \ge 1\text{ m}$ 20 mm'yi **−%3..−%7 iyileştirir**, 3 mm'yi değiştirmez |
| Meltmount 20 mm LTE ölçümü | Doğrudan ölçüm bulunamadı | **BULUNAMADI** | 0,446 (2×2×20) / 0,466 (3×3×20) | Ayırt edici eksik ölçüm |
| DOI zaman kayması (20 mm LSO/LYSO) | Analitik ($n=1,82$, $\mu=0,0819\text{ mm}^{-1}$): eğim $(n-1)/c = \mathbf{2,735\text{ ps/mm}}$, $\sigma_z = 5,41\text{ mm}$, tek dedektör $\sigma_{\text{DOI}} = 14,8\text{ ps}$, koinsidans **49,3 ps FWHM**. Literatür: ~50–75 ps (Kratochwil 2025 Tablo I **[BİRİNCİL]**; Toussaint 2019 / Gundacker 2014 **[ARAMA ÖZETİ]**) | `2510.05461.txt` Denklem 12 & Tablo I **[BİRİNCİL]** | `length_check_tm14.json`: ilk foton derinlik $\sigma = \mathbf{15,1\text{ ps}}$ (**50,3 ps FWHM**), ama `bagimsiz_tm15.json` P11 toplam DOI payı **68,7 ps** | DOI payı analitik 49,3 ps'den 68,7 ps'ye çıkar: doğrusal fark **19,4 ps**, karesel fark $\sqrt{68{,}7^2-49{,}3^2} \approx$ **48 ps**. (Toplam CTR'deki karşılığı ayrı bir sayıdır: 102,8 − 90,9 = 11,9 ps, Böl. 7.2.) Fazlalığın olası kaynağı `ContactWrap`'in derinlikle %57 değişen LCE'sinin zaman yürümesidir |
| Tek ışın izleme sınır denetimi | Çıplak kristal, $n_c = 1,82$, soğurmasız (kapalı biçim ayna açılımı) | `bagimsiz_tm15.json` `limit_checks` **[DOĞRULANDI]** | 2×2×3: LCE 0,6069 vs 0,6072, ilk varış 9,11 vs 9,11 ps; 2×2×20: LCE 0,6013 vs 0,6004, ilk varış 60,71 vs 60,71 ps | Işın izleme bu iki sınır durumda kapalı biçimle %0,15 içinde uyumlu (sargı, soğurma ve saçılma bu denetimin dışında) |

### 2.2 Temel keşif: `ContactWrap` ($n_w = 1,37$) neden iki yönlü hatayı üretiyor?

TM.12'de Teflon sarım kristale optik temasta ($n_w = 1,37$) modellendi. Oysa sarılı PTFE bant kristalle optik temas kurmaz; arada ince hava aralığı ($n_w = 1,0$) bulunur (veya yalnızca küçük bir alanda kısmi temas vardır):
- **TIR kritik açısı:** Hava aralığında $\theta_c = \arcsin(1,0/1,82) = \mathbf{33,3^\circ}$; $n_w = 1,37$ temaslı sargıda $\theta_c = \arcsin(1,37/1,82) = \mathbf{48,8^\circ}$.
- **20 mm uzun kristalde:** $33,3^\circ\text{–}48,8^\circ$ arasındaki eksenel ışık kılavuzu fotonları temaslı sargıda TIR yapamayıp Teflon'da dağınık saçılır; bu hem LCE'yi düşürür (P11: 6145 → 5012 pe) hem geçiş kuyruğunu uzatır ($t_{90} = 774\text{ ps}$) hem de LCE'nin derinlikle 0,430 → 0,673 (%57!) değişmesine yol açarak DOI zaman yürümesini şişirir.
- **3 mm kısa kristalde:** Aynı temaslı sargı, kısa küpte TIR ile tuzaklanacak ışığı kırarak 3 mm LCE'sini **0,789'a şişirir**.

Mevcut `validation/tm12/runs_tm12.json` verisi bu iki yönlü etkiyi doğrudan kanıtlar (P10 = 3 mm, P11 = 20 mm, aynı LSO:Ce:0,2%Ca ve NUV-HD):

| Optik model (`runs_tm12.json`) | P1 (3 mm) [ps] | P7 (3 mm) [ps] | P10 (3 mm) [ps] | P11 (20 mm) [ps] | P11 sapması (ölç. 98) | P11/P10 oranı (ölç. 1,633) |
|---|---|---|---|---|---|---|
| `published` (`ContactWrap` $n_w=1,37$) | 64,7 | 51,6 | 49,2 (9308 pe) | 104,6 (5012 pe) | **+%6,8** | 2,126 (**+%30,2**) |
| `gap0.10` (hava aralığı, $\sigma=0,10$) | 63,8 | 50,4 | 48,1 (8311 pe) | 95,4 (6145 pe) | **−%2,6** | 1,983 (+%21,4) |
| `gap0.05` (hava aralığı, $\sigma=0,05$) | 66,0 | 51,2 | 49,2 (7490 pe) | 92,8 (5771 pe) | **−%5,3** | 1,886 (+%15,5) |
| `gap0.00` (hava aralığı, cilalı $\sigma=0$) | 68,4 | 52,0 | 49,2 (5965 pe) | 88,8 (5348 pe) | **−%9,4** | 1,806 (+%10,6) |

Hava aralığına geçildiğinde 20 mm kötümserliği **tamamen ortadan kalkar** (−%5..−%9,4), 3 mm P1–P6 hafifçe yükselir (+%1..6) ve **iki yönlü hata tek yönlüye (her iki boyda da iyimser) döner**. (Not: `gap0.00`'ın gres LTE'si 0,365 olup Gundacker 2013 benzetiminin 0,682'sinin altındadır; fiziksel yüzey büyük olasılıkla hafif pürüzlü hava aralığı veya ölçülmüş DAVIS/RealSurface LUT'udur.)

### 2.3 3 mm'yi kötüleştirip 20 mm'yi iyileştiren (veya 20/3 oranını düzelten) düzenekler

| # | Düzenek | 3 mm beklenen değişim | 20 mm beklenen değişim | 20/3 oranı değişimi | Yayımlanmış girdi / kaynak durumu |
|---|---|---|---|---|---|
| 1 | **Hava aralıklı Teflon ($n_w=1,0$, $\sigma=0\text{–}0,05\text{ rad}$)** (`ContactWrap` $n_w=1,37$ yerine) | **+%0..+%6** | **−%11..−%15** | **−%15..−%20** | `runs_tm12.json` doğrudan hesap; $R=0,98$ ikinci el, $\sigma$ **VARSAYIM** (`sourced: false`) |
| 2 | **SiPM reçine/cam penceresi ($n_{\text{win}}=1,41\text{–}1,53$, $t=200\text{–}400\,\mu\text{m}$)** | **+%4..+%9** (geniş açılı foton kaybı + $n$ darboğazı) | **+%0..+%2** (dar açılı erken fotonlar) | **−%3..−%7** | P7 vs P8 (+%8,6, ×1,1 LTE) **[BİRİNCİL]**; P1–P6 kalınlık/indis **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| 3 | **SiPM silikon/ARC yüzeyinde açısal Fresnel yansıması + açısal PDE** | **+%3..+%8** (3 mm'de geliş açısı geniş: $30^\circ\text{–}60^\circ$) | **+%0..+%2** (20 mm'de normale yakın) | **−%3..−%6** | Açısal $R(\theta)$ / ARC kalınlığı **BULUNAMADI** (`sourced: false`) |
| 4 | **Gerçek hacim soğurma boyu ($L_{\text{abs}} \ge 1000\text{ mm}$) + `gauss_fit` CTR** | −%1..%0 | **−%5..−%9** | **−%4..−%8** | `gauss_fit` **[BİRİNCİL]**; $L_{\text{abs}} \gg 1\text{ m}$, $L_{\text{sc}} = 138\text{ mm}$ **[ARAMA ÖZETİ — DOĞRULANMADI]** |

---

## Soru 3 ve 4 — Eşik, elektronik; ışık verimi ve algılanan foton

| Madde | Gundacker 2020 (KS.1) **[BİRİNCİL]** | Lee 2025 (KS.4, PMC12360412) **[KİLİT + ARAMA ÖZETİ]** | Gundacker 2023 (KS.6, `ace8ee`) **[KİLİT + ARAMA ÖZETİ]** | Bizim model (TM.12/14) |
|---|---|---|---|---|
| Eşik yöntemi ve aralığı | Her nokta için 2–140 mV (0,05–3,5 spe) taranır, eğri uydurmanın minimumu alınır (Şek. 8 en iyi: 0,5–1,5 spe; Böl. 3.2) | 100 mV'a kadar taranmış; yükselme sınıflandırması 10–70 mV **[ARAMA ÖZETİ]** | LYSO için açık eşik değeri **BULUNAMADI** (en iyi eşik **VARSAYIM**) | 0,15–24 spe taranıp en iyisi (P7: 1,0, P11: 0,5, S2: 0,5, S3: 0,4 spe; sınırda kalmıyor) |
| Tek hücre darbesi ve gürültü | 40 mV/SPAD, %10–90 ≈ 700 ps, 90 mV/ns, gürültü **1,07 mV rms** (0,027 spe), 1,5 GHz Butterworth + undershoot, 3,5 GHz / 20–40 GS/s (Böl. 3.2, 3.3, 3.5) | Gürültü **1,6 mV rms**, 2 GHz / 38 dB, 3,5 GHz / 40 GS/s; tek hücre genliği (mV) **BULUNAMADI** | Gürültü **4 mV rms**, tek hücre ~130 mV (0,031 spe), eğim ~0,3 mV/ps, 4 GHz / 40 GS/s (`criteria_ks6.json`) | $\tau_r=0,2\text{ ns}$, $\tau_f=2\text{ ns}$, 3 GHz, 0,031 spe (eğim 3,90/ns; KS.6'da 2,31/ns — TM.14'te etkisi %0,3) |
| SPTR'den gürültü çıkarımı | **Çıkarılmış** (42 ps lazer + 28–80 ps gürültü karesel; Tablo 4, Şek. 6–7) | `criteria_ks4.json`: 45 ve 55 ps (çıkarım ayrıntısı tam metinde **DOĞRULANMADI**) | Tam metinde **DOĞRULANMADI** (benzer grup yöntemi varsayılır) | Ayrı gürültü eklenir; çift sayım yok (TM.14) |
| CTR tanımı ve hata | İki eş dedektör, fotopik $(\mu-1,5\sigma, \mu+2\sigma)$, **Gauss uydurma** FWHM; **±3 ps** (Tablo 4, 7; Böl. 3.2) | İki eş dedektör, LGSO için tek **Gauss uydurma** FWHM **[ARAMA ÖZETİ]**; **±1 ps** (`KOR_SINAMA_2_MUHUR.json`) | İki eş dedektör, ±2σ fotopik (`criteria_ks6.json`), **±3 ps** (`KOR_SINAMA_3_MUHUR.json`); uydurma ayrıntısı **DOĞRULANMADI** | Kırpılmış 5σ standart sapma (`gauss_fit` 20 mm'de −%2,5) |
| Kristal ILY ve 3/20 mm partisi | Agile LSO: 0,4%Ca 32,0, 0,2%Ca 39,2; CPI LYSO 41,1 ph/keV (±%10, PMT R2059 + Geant4 LTE=0,66). 3 ve 20 mm 0,2%Ca aynı parti mi: **BULUNAMADI** | OXIDE Fast-LGSO; ILY (28000) ve kinetik başka yayınlardan aktarıldı; 3/20 mm aynı parti mi: **BULUNAMADI** | TAC LYSO:Ce,Mg (40000 bağıl); 3 ve 20 mm için ayrı kinetik ölçüldü (`criteria_ks6.json`) | Kilit değerleri |
| PDE, geliş açısı ve 511 keV doyma | **Yayım ağırlıklı** (%59, ±%5; LED, CT/AP hariç). Açısal PDE ve doyma **ÖLÇÜLMEDİ** | 420 nm tepe 12 V'ta 0,63; 15,5 V ve yayım ağırlığı **ÖLÇÜLMEDİ** | A–D: 420 nm 0,60 × bağıl PDE (yayım ağırlığı belirsiz); E: 0,59 | Sabit, açısız, doğrusal (doymasız) |

**511 keV'te SiPM doyma denetimi:** `2608.05824.txt` (Qiu & Xie 2026, Böl. III-D & Şek. 4 **[BİRİNCİL]**) dinamik mikro-hücre doluluk modelinin 511 keV'te ilk 1 ns boyunca doğrusal eğriyle neredeyse çakıştığını gösterir (*"nearly coincident with the TTS-convolved linear curve on the first nanosecond"*). Doğrudan hesap: S1'de (2×2 mm, $M = 2464$ hücre, $N_{\text{det}} \approx 5260$) ilk 200 ps zamanlama penceresinde ateşlenen hücre sayısı $\approx 5260 \times (0,2/33) \approx 32$ (**%1,3 doluluk**); P7'de (2×2 mm altında ~2500 hücre) ilk 200 ps'de ~50 (**%2,0 doluluk**). Dolayısıyla mikro-hücre doyması öncü kenar zamanlamasında **ihmal edilebilir** (<%1 CTR etkisi); asıl etkisi enerji spektrumundadır (`2305.14855.txt` s. 11).

---

## Soru 5 ve 6 — Sintilasyon başlangıcı ve çapraz konuşma

### 5.1 Sintilasyon başlangıcı, elektron izi ve Compton payı
- **İki bileşenli yükselme (LYSO:Ce, P9):** `gundacker2020.txt` Tablo 6 dipnot b **[BİRİNCİL]**: $8 \pm 8\text{ ps}$ (%83±6) + $304 \pm 120\text{ ps}$ (%17±6); tek 68 ps yaklaşımı ilk foton yoğunluğunu düşük gösterir. LSO:Ce:Ca (0,2% ve 0,4%Ca) Ca katkısı sayesinde yavaş yükselme bileşenini bastırır ve tek hızlı yükselme ($9\pm9$ ve $10\pm10\text{ ps}$) verir (`gundacker2020.txt` Tablo 6; Gundacker 2018 **[ARAMA ÖZETİ]**).
- **X-ışını (40 keV) vs 511 keV farkı:** `gundacker2020.txt` Böl. 3.4 & 5.4'te BaF2 için VUV detektör duyarlılığı farkı tartışılır; LSO/LYSO için 40 keV ile 511 keV arasında zamanlamayı değiştirecek sistematik bir yükselme farkı metinde **BULUNAMADI**.
- **511 keV elektron izi:** LSO/LYSO'da 511 keV fotoelektron izi ~100–150 µm (en çok ~400–500 µm; `2510.05461.txt` s. 9 **[BİRİNCİL]**; **[ARAMA ÖZETİ]**). $c/n \approx 0,165\text{ mm/ps}$ hızında 150 µm geçiş süresi **~0,9 ps**'dir; 3 mm'deki %13–15 CTR açığını açıklayamaz.
- **Compton çoklu etkileşimi ve K-kabuğu X-ışını:** `2510.05461.txt` Böl. III-F (s. 9) **[BİRİNCİL]** fotoelektrik sonrası birkaç mm gidebilen K-kabuğu X-ışınlarını ve Compton + fotoelektrik çoklu etkileşimlerini analitik modellerin başlıca sınırlaması olarak belirtir. 3 mm'de fotopik çoğunlukla tek nokta iken, 20 mm'de çoklu etkileşim payı yüksektir; CTR'ye kesin ps katkısı Geant4 gerektirir (**ÖLÇÜLMEDİ**).

### 5.2 Çapraz konuşma (gerçek çalışma aşırı gerilimlerinde!)

| Nokta | Aygıt | Gundacker 2020 $V_{\text{BD}} / V_{\text{bias}} / V_{\text{OV}}$ [V] **[BİRİNCİL]** | Doğrudan CT ($P_{\text{CT}}$) | Gecikmeli CT / Artçı (AP) | Kaynak ve doğrulama durumu |
|---|---|---|---|---|---|
| P1 | HPK S13360-3050 (50 µm) | 51,5 / 62 / **10,5 V** (%20,4) | 3 V'ta **%6** **[BİRİNCİL]**; 5 V'ta %20–30; 10,5 V veri sayfası dışı (>%50?) **[ARAMA ÖZETİ]** | ~3 V'ta DeCT ~%2, AP <%2 | `1606.05186.txt` Böl. 5.3–5.4 **[BİRİNCİL]** (düşük $V_{\text{OV}}$!); yüksek $V_{\text{OV}}$ **[DOĞRULANMADI]** |
| P2 | HPK S14160-3050HS (50 µm) | 38,3 / 48 / **9,7 V** (%25,3) | 3 V'ta %20–21; 5 V'ta %30–45; 9,7 V veri sayfası dışı **[ARAMA ÖZETİ]** | **BULUNAMADI** | **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| P3 | Ketek PM3325-WB (25 µm) | 24,1 / 36 / **11,9 V** (%49,4) | 2,5 V'ta %12, 5 V'ta %26; 11,9 V veri sayfası dışı **[ARAMA ÖZETİ]** | 2,5 V AP %1, 5 V AP %5; DeCT <%0,1 | **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| P4 | Ketek PM3350-WB (50 µm) | 25,3 / 37 / **11,7 V** (%46,2) | %20 rel OV (~5 V)'ta <%20; 11,7 V veri sayfası dışı **[ARAMA ÖZETİ]** | ~%1–5 (5 V) | **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| P5 | SensL MicroFJ-30035 (35 µm) | 24,4 / 32 / **7,6 V** (%31,1) | ~5 V ($U_{\text{rel}}=0,20$)'ta ~%18–20 **[BİRİNCİL Şek. 25c]**; 5 V+ %40–50 **[ARAMA ÖZETİ]** | DeCT ~%2, AP <%1 (~5 V) | `1606.05186.txt` **[BİRİNCİL]** (düşük $V_{\text{OV}}$); 7,6 V **[DOĞRULANMADI]** |
| P6 | Broadcom AFBR-S4N44C013 (30 µm) | 27,3 / 38 / **10,7 V** (%39,2) | 3 V'ta <%10, 7 V'ta %25–30+; 10,7 V **BULUNAMADI** | **BULUNAMADI** | **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| P7–P11, E | FBK NUV-HD (40 µm) | 27,1 / 38 / **10,9 V** (P8: 28,6 / 39 / **10,4 V**; E: ~9,9 V) | **30 µm** 6,5 V'ta **%23** **[BİRİNCİL]**; 40 µm 8–9 V+ >%40–50 **[ARAMA ÖZETİ]** | 30 µm 6,5 V DeCT ~%2, AP <%1 | `1606.05186.txt` **[BİRİNCİL]** (farklı hücre ve $V_{\text{OV}}$!); Gola 2019 **[ARAMA ÖZETİ — DOĞRULANMADI]** |
| S1–S3 | Broadcom NUV-MT (40 µm) | 32,5 / 48 / **15,5 V** (%47,7) | 10 V: **%21,9±0,4**, 12 V: **%26,5±0,3** (23°C: %27,3), 16 V: **%34,8±0,3** → 15,5 V: **%33,8** | 12–16 V DeCT **%0,72–1,15**, AP **%0,59–0,71**, cihaz-cihaz dış CT **%0,10–0,14** | `2608.19156.txt` Böl. 5.3–5.6 **[BİRİNCİL]** |
| A–D | FBK NUV-HD-CHK LF2 (maskesiz, M0, M1, M3) | ~32,5 / 38 / **~5,5 V** | **BULUNAMADI** | **BULUNAMADI** | Tam metin (`ace8ee`) okunmadı |

- **Kristal kaynaklı dış çapraz konuşma:** Gola ve ark. 2014 (*PMB* **59** 3615, DOI `10.1088/0031-9155/59/13/3615`) **[ARAMA ÖZETİ]** L(Y)SO kristali SiPM'e takıldığında çığ fotonlarının kristalden ve sargıdan geri yansıyarak komşu hücreleri tetiklediğini ve etkili çapraz konuşmayı ciddi biçimde artırdığını gösterir; sayısal büyütme çarpanı tam metin okunmadığı için **DOĞRULANMADI**.
- **Düzenek ve DetForge modelinin denetimi (`crates/df-engine-lod0/src/timing.rs` `AvalancheNoise`):**
  1. CTR'yi bozan asıl mekanizma **doğrudan (gecikmesiz) çapraz konuşmadır**: birincil fotoelektron başına rastgele çığ çokluğu $M \ge 1$ yaratarak öncü kenar genliğinde fazladan gürültü faktörü ($F_{\text{ENF}}$, tanım ve formül 3. maddede) ve buna bağlı ek zaman yürümesi oluşturur.
  2. Gecikmeli CT (%0,7–2, ~1–10 ns) ve artçı darbe (<%1–2, 10–1000 ns) ilk 200 ps zamanlama penceresinde ihmal edilebilir.
  3. Bizim `AvalancheNoise::extend` fonksiyonumuz her çığa Poisson($\lambda$) gecikmesiz ikincil çığ ekleyerek Borel kümesi üretir ($\lambda = -\ln(1-P_{\text{CT}})$; $P_{\text{CT}}$ = en az bir ikincil çığ olasılığı, $R(>1{,}5)/R(>0{,}5)$ ile ölçülen). $F_{\text{ENF}} = \langle M^2\rangle/\langle M\rangle^2$ tanımıyla Borel modelinde $F_{\text{ENF}} = 1/(1-\lambda) = 1/(1+\ln(1-P_{\text{CT}}))$ olur; $P_{\text{CT}} = 0{,}338$ için $\lambda = 0{,}412$, $F_{\text{ENF}} = 1{,}70$. `2608.05824.txt` Böl. II-F ve Ek V'teki **[BİRİNCİL]** $1/(1-P_{ct})$ de aynı Borel modelidir, fakat orada $P_{ct}$ Poisson **ortalamasıdır** (bizim $\lambda$); ölçülen olasılık (0,338) o formüle doğrudan konursa 1,51 çıkar ve gürültü eksik hesaplanır. Mekanizma yönü doğru olmakla birlikte, sonlu komşu hücresi (4–8 komşu) yerine sınırsız Borel kuyruğu $P_{\text{CT}} > 0,30$'da büyük kümeleri biraz abartabilir; öte yandan ikincil çığların kendi küçük yayılma gecikmesi (onlarca ps) ihmal edilmiştir.
  4. **Kritik not:** Gundacker 2020'nin kendi MC'si çapraz konuşma olmadan 59–60 ps (bare) ve 65 ps (resin) verdiği için, çapraz konuşma açığın **tek** kaynağı değildir; ama 20 mm optiği düzeltildikten sonra yüksek aşırı gerilimli noktalarda gerçek bir katkı adayıdır.

---

## Soru 7 — Bağımsız ikinci hesap, elle analitik hesap ve yeni adaylar

### 7.1 Literatürdeki istatistik modelleri
1. **Sıra istatistiği ($k$'inci fotoelektron):** Fishburn & Charbon (2010); Seifert ve ark. (2012); Kratochwil ve ark. (2025, `2510.05461.txt` Denklem 3–4 **[BİRİNCİL]**):
   $$p_{k:M}(t) = \frac{M!}{(k-1)!(M-k)!}\,[F(t)]^{k-1}\,[1-F(t)]^{M-k}\,f(t)$$
2. **Cramér–Rao Alt Sınırı (CRLB / Fisher bilgisi):** Seifert, van Dam, Schaart 2012 (*PMB* **57** 1797); Kratochwil ve ark. (`2510.05461.txt` Denklem 8 & 12 **[BİRİNCİL]**):
   $$I(\theta) = \int \frac{[\partial_\theta f(t;\theta)]^2}{f(t;\theta)}\,dt, \qquad \text{CTR}_{\text{CRLB}} = 3{,}33\,\sqrt{\frac{1}{N\,I(\theta)}}$$
   DOI yanlılığı ile: $\text{CTR}_{\text{CRLB,biased}} = 3{,}33\,\sqrt{\sum_{\text{DOI}} \hat{P}_{\text{att}}(\text{DOI})\left[t_{\min}^2(\text{DOI}) + \frac{1}{M\,I(\text{DOI})}\right]}$, $t_{\min}(\text{DOI}) = (\text{DOI}-x_0)(1-n)/c$.
3. **Vinogradov (2018) / Gundacker (2020) Denklem (2)** (`gundacker2020.txt` s. 16 **[BİRİNCİL]**): $\text{CTR} = 3{,}33\sqrt{\tau_{d,\text{eff}}(1{,}57\tau_r + 1{,}13\sigma_{\text{SPTR+PTS}})/(\text{PDE}\cdot\text{LTE}\cdot\text{ILY}_{511})}$.

### 7.2 Elle analitik hesap (P7, P10, P11)

Ortak sabitler: $E = 0{,}511\text{ MeV}$, $\text{FWHM}/\sigma = 2{,}35482$, $3{,}33022 = 2{,}35482\sqrt{2}$, $\text{PDE} = 0{,}59$, $\text{SPTR} = 68\text{ ps FWHM} \Rightarrow \sigma_{\text{SPTR}} = 68 / 2{,}35482 = 28{,}877\text{ ps}$. 2×2×3 mm PTS: $\sigma_{\text{PTS}} = 25{,}2\text{ ps} \Rightarrow \sigma_{\text{SPTR+PTS}} = \sqrt{28{,}877^2 + 25{,}2^2} = 38{,}326\text{ ps}$.

1. **P7 (LSO:Ce:0,4%Ca, 2×2×3 mm; LY = 32000/MeV, $\tau_r = 10\text{ ps}$, 7,5 ns %5 + 32,4 ns %95):**
   - $\tau_{d,\text{eff}} = (0{,}05/7{,}5 + 0{,}95/32{,}4)^{-1} = (0{,}006667 + 0{,}029321)^{-1} = 27{,}787\text{ ns} = 27787\text{ ps}$.
   - $N_{\text{det}}(\text{LTE}=0{,}79) = 0{,}511 \times 32000 \times 0{,}59 \times 0{,}79 = 7621{,}7\text{ pe}$.
   - PTS = 0: $3{,}3302\sqrt{27787 \times (15{,}70 + 1{,}13 \times 28{,}88) / 7621{,}7} = 3{,}3302\sqrt{176{,}2} = \mathbf{44{,}2\text{ ps}}$.
   - PTS = 25,2 ps: $3{,}3302\sqrt{27787 \times (15{,}70 + 1{,}13 \times 38{,}33) / 7621{,}7} = 3{,}3302\sqrt{215{,}1} = \mathbf{48{,}8\text{ ps}}$ (bare LTE = 0,726: **51,0 ps**; reçineli LTE = 0,66: **53,4 ps**).
2. **P10 (LSO:Ce:0,2%Ca, 2×2×3 mm; LY = 39200/MeV, $\tau_r = 9\text{ ps}$, 10,8 ns %5 + 35,0 ns %95):**
   - $\tau_{d,\text{eff}} = (0{,}05/10{,}8 + 0{,}95/35{,}0)^{-1} = (0{,}004630 + 0{,}027143)^{-1} = 31{,}474\text{ ns} = 31474\text{ ps}$.
   - $N_{\text{det}}(\text{LTE}=0{,}79) = 0{,}511 \times 39200 \times 0{,}59 \times 0{,}79 = 9336{,}5\text{ pe}$.
   - PTS = 0: $3{,}3302\sqrt{31474 \times (14{,}13 + 32{,}63) / 9336{,}5} = 3{,}3302\sqrt{157{,}6} = \mathbf{41{,}8\text{ ps}}$.
   - PTS = 25,2 ps: $3{,}3302\sqrt{31474 \times (14{,}13 + 43{,}31) / 9336{,}5} = 3{,}3302\sqrt{193{,}6} = \mathbf{46{,}3\text{ ps}}$ (bare LTE = 0,726: **48,3 ps**; reçineli LTE = 0,66: **50,7 ps**).
3. **P11 (LSO:Ce:0,2%Ca, 2×2×20 mm; LTE = 0,47):**
   - $N_{\text{det}}(\text{LTE}=0{,}47) = 0{,}511 \times 39200 \times 0{,}59 \times 0{,}47 = 5554{,}7\text{ pe}$.
   - PTS = 0 (DOI yok): $3{,}3302\sqrt{31474 \times 46{,}76 / 5554{,}7} = 3{,}3302\sqrt{265{,}0} = \mathbf{54{,}2\text{ ps}}$ (LTE = 0,4434: **55,8 ps**).
   - Analitik 20 mm DOI katkısı ($\mu = 0{,}0819\text{ mm}^{-1}$, $L = 20\text{ mm}$, $n = 1{,}82$): $x_0 = 1/\mu - L e^{-\mu L}/(1-e^{-\mu L}) = 7{,}384\text{ mm}$; $\sigma_z = \sqrt{1/\mu^2 - L^2 e^{-\mu L}/(1-e^{-\mu L})^2} = 5{,}41\text{ mm}$; $\sigma_{\text{DOI}} = 5{,}41 \times (0{,}82/0{,}29979) = 14{,}80\text{ ps} \Rightarrow \text{CTR}_{\text{DOI}} = 3{,}3302 \times 14{,}80 = \mathbf{49{,}3\text{ ps}}$.
   - `bagimsiz_tm15.json` derinlik-bilinen Fisher (69,8 ps) ile karesel toplam: $\sqrt{69{,}8^2 + 49{,}3^2} = \mathbf{85{,}5\text{ ps}}$; derinlik-bilinen öncü kenar (76,4 ps) ile: $\sqrt{76{,}4^2 + 49{,}3^2} = \mathbf{90{,}9\text{ ps}}$ (oysa tam öncü kenar 102,8 ps: **toplam CTR** farkı +11,9 ps; bu, DOI payının 49,3 → 68,7 ps büyümesinin toplamdaki karşılığıdır ve olası kaynağı `ContactWrap` derinlik-LCE zaman yürümesidir).

### 7.3 Bağımsız ikinci hesap sonuçları (`validation/tm15/bagimsiz_tm15.json`)

| Nokta | Bağımsız LCE / DetForge LCE | B: Fisher geçişsiz [ps] | B: Fisher tam (DOI bilinen) [ps] | A: Sıra istatistiği [ps] (en iyi $k$) | C: Öncü kenar, DOI bilinen [ps] | C: Öncü kenar [ps] (eşik [spe]) | DetForge [ps] | C / DetForge | Ölçüm [ps] |
|---|---|---|---|---|---|---|---|---|---|
| P7 | 0,7898 / 0,7891 (1,001) | 36,79 | 47,80 | 58,07 ($k=4$) | 49,72 | **50,66** (1,0) | 51,65 | **0,981** | 63 |
| P10 | 0,7891 / 0,7891 (1,000) | 35,26 | 45,85 | 56,09 ($k=5$) | 48,05 | **49,16** (1,5) | 49,21 | **0,999** | 60 |
| P11 | 0,4434 / 0,4462 (0,994) | 48,59 | 69,77 | 111,06 ($k=2$) | 76,44 | **102,80** (0,5) | 104,63 | **0,983** | 98 |
| S2 | 0,7024 / 0,7018 (1,001) | 38,41 | 53,29 | 66,10 ($k=3$) | 58,51 | **58,63** (0,5) | 57,50 | **1,020** | 67 |
| S3 | 0,4340 / 0,4335 (1,001) | 49,60 | 75,46 | 117,53 ($k=1$) | 88,67 | **107,99** (0,4) | 106,97 | **1,010** | 102 |

`author_inputs` (bağımsız hesap, ani optik + $\sigma_{\text{PTS}} = 25{,}2\text{ ps}$, 0,4 ns, 1,5 GHz, 1,07/40 spe; girdiler Gundacker 2020 tam metninden **[BİRİNCİL]**). Makale %73 ve $\text{LTE}\cdot\text{PDE} = 0{,}43$ değerini açıkça reçinesiz SiPM için verir (*"including the gain from the direct coupling to the FBK SiPM without resin"*, Böl. 5.6, s. 16). Bu nedenle önceki sürümde `P7_author_inputs` adıyla verilen sonuç aslında **P8** düzeneğidir; P7 için ayrı hesap eklendi:

| Durum | Büyüklük [ps] | P8, reçinesiz (LTE 0,73; LTE·PDE 0,43) | P7, reçineli (LTE 0,66; LTE·PDE 0,389) |
|---|---|---|---|
| Standart ($\sigma = 39\text{ ps}$) | Fisher | 44,10 | 46,34 |
| | Öncü kenar | 45,46 | 48,17 |
| | Öncü kenar, +7 Cherenkov (%30 ek dalg.) | 46,90 (+%3,2) | 49,44 (+%2,6) |
| `SPTR = 0`, PTS = 25,2 ps | Fisher | 35,96 | 37,79 |
| | Öncü kenar | 39,01 | 40,80 |
| | Öncü kenar, +7 Cherenkov (%30 ek dalg.) | 40,09 (+%2,8) | 41,82 (+%2,5) |
| İkisi de 0 | Sıra istatistiği | 21,94 | 23,47 |
| | Öncü kenar (eşik alt kenarda: 0,15 spe) | 29,00 | 30,54 |

P7 sütununun sınırları: 0,66 değeri Tablo 3'ten ($n_c = 1{,}42$, 3×3×3 mm, "guidance or approximative") alınır; P7'ye ait olduğu **ÇIKARIMDIR** (0,73/1,1 = 0,664 ile tutarlı). 39 ps birleşik yayılımın reçineli düzenekte de geçerli olduğu **VARSAYIMDIR**. Ölçülen değerler P7 63 ps, P8 58 ps'dir; iki sütun da ölçümün belirgin altındadır.

**Ayırt edici sonuç:** DetForge ve ayrı yazılmış Python uygulaması, sınanan beş noktada (P7, P10, P11, S2, S3) yaklaşık %2 düzeyinde uyumludur (oran 0,981–1,020). Girdiler (`published`) ve fizik modeli ortak olduğundan bu uyum ortak girdi/model hatasını göremez ve sınanmayan noktalara genellenemez. Beş noktadaki ölçüm sapması uyum düzeyinden büyük olduğu yerde paylaşılan optik/sensör/girdi modeli daha olası kaynaktır.

### 7.4 TM.13–14'te denenmemiş 8 yeni fiziksel aday

| # | Aday kimliği | Düzenek | Kaynak ve doğrulama | 3 mm beklenen | 20 mm beklenen | 20/3 oranı | Çürütme sınaması |
|---|---|---|---|---|---|---|---|
| 1 | `wrap_airgap_s005` | Hava aralıklı Teflon ($n_w=1,0$, $R=0,98$, $\sigma=0,05\text{ rad}$; uçlar 0 ve 0,10) — `ContactWrap` $n_w=1,37$ yerine | $n_w=1,0$ fiziksel hava aralığı; $R=0,98$ ikinci el, $\sigma$ **VARSAYIM** (`sourced: false`) | +%0..+%6 | **−%11..−%15** | **−%15..−%20** | Meltmount'lu 3 ve 20 mm mutlak LCE ölçümü 20 mm'de ≤0,45 çıkarsa çürür |
| 2 | `wrap_realsurface_davis` | Geant4 RealSurface 2.2 ölçülmüş DAVIS LUT (LSO/LYSO + Teflon, kaynaksız $\sigma$ yok) | `df-optics` içinde hazır; LUT veri dosyası depoda yok (**ÖLÇÜLMEDİ**) | +%2..+%6 | −%5..−%12 | −%7..−%16 | LUT verisiyle 20 mm/3 mm oranı %15'ten çok saparsa çürür |
| 3 | `resin_index_p7` / `sipm_window_ks1_bracket` | KS.1'de reçine/cam pencere ($n_{\text{win}}$, $t$) + bare SiPM ayrımı (P8/P10/P11 bare, P1–P7 pencereli) | P7 vs P8 (reçineli vs bare, ×1,1 LTE) **[BİRİNCİL]**; P1–P6 pencere kalınlık/indis **[ARAMA ÖZETİ — DOĞRULANMADI]** | **+%4..+%9** (P1–P7) | +%0..+%2 | **−%3..−%7** | Reçineli vs reçinesiz P7/P8 farkı <2 ps çıkarsa çürür (ölçüm +5 ps) |
| 4 | `angular_fresnel_si` | SiPM silikon/ARC yüzeyinde açısal Fresnel yansıması ve açısal PDE düşüşü | Açısal $R(\theta)$ / ARC kalınlığı **BULUNAMADI** (`sourced: false`) | **+%3..+%8** | +%0..+%2 | **−%3..−%6** | Geniş açılı ($45^\circ\text{–}60^\circ$) PDE ölçümü normal gelişten <%5 saparsa çürür |
| 5 | `lyso_two_rise` | P9 (LYSO:Ce) iki bileşenli yükselme: $8\text{ ps}$ (%83) + $304\text{ ps}$ (%17) | `gundacker2020.txt` Tablo 6 dipnot b **[BİRİNCİL]** (`sourced: true`) | P9: **−%6..−%12** (diğer 3 mm: %0) | %0 | %0 | P9'u öteki 3 mm noktalarıyla aynı −%15 sapma bandına taşır |
| 6 | `cherenkov_fluct30` | 7 Cherenkov fotonu (390–750 nm), PDE 0,42 (bare ×1,1), Poisson üstüne **%30 ek dalgalanma** | `gundacker2020.txt` Böl. 3.5, 4.2, 5.2 **[BİRİNCİL]** (`sourced: true`) | +%2..+%4 | +%1..+%4 | ~%0 | Tek başına <%5 (`KUCUK`); BGO/LSO karışımı bileşik testte sınanır |
| 7 | `bulk_attenuation_vdl` | Gerçek yüksek saflık hacim soğurması ($L_{\text{abs}} \ge 1000\text{ mm}$) + Rayleigh saçılması ($L_{\text{sc}} = 138\text{ mm}$) | van der Laan 2010 **[ARAMA ÖZETİ — DOĞRULANMADI]** (`sourced: false`) | %0..+%1 | **−%3..−%7** | **−%3..−%8** | 20 mm geçiş ölçümü $L_{\text{abs}}=300\text{ mm}$ ile uyumlu çıkarsa çürür |
| 8 | `spad_shape_undershoot_enf` / `chain_ks1_20gs` | Gerçek SPAD darbesi (400 ps, 1,5 GHz, 1,07/40 spe) + 20 GS/s (50 ps) örnekleme + yüksek geçiren undershoot + tek hücre kazanç yayılımı | 400 ps, 1,5 GHz, 1,07 mV, 20 GS/s **[BİRİNCİL]**; undershoot kesimi ve $\sigma_G/G$ **BULUNAMADI** | +%1..+%6 | +%0..+%3 | −%1..−%3 | Şekil 17 SPTR=0 analog−dijital farkını (38 ps) yeniden üretmezse çürür |
| 9 *(ek)* | `multi_interaction_compton` | 20 mm'de 511 keV Compton + fotoelektrik çoklu etkileşim ve K-kabuğu X-ışını derinlik profili | Mekanizma `2510.05461.txt` s. 9 **[BİRİNCİL]**; enerji-derinlik tablosu **ÖLÇÜLMEDİ** (`sourced: false`) | ~%0 | −%4..+%3 (belirsiz) | Belirsiz | Geant4 511 keV çoklu etkileşim tablosuyla tek nokta DOI karşılaştırması |

### 7.5 En olası üç aday (gerekçesiyle sıralı)

1. **1. Sıra — Hava aralıklı / ölçülmüş yüzeyli Teflon optiği (`wrap_airgap_s005` / `wrap_realsurface_davis`, + gerçek $L_{\text{abs}}$):** İki yönlü hatayı (3 mm iyimser, 20 mm kötümser) tek başına tersine çevirebilen ve `runs_tm12.json` ile 20 mm'de −%11..−%15, 3 mm'de +%0..+%6 etkisi doğrudan hesaplanmış tek fiziksel düzenektir. Ayrıca analitik DOI ayrıştırması `ContactWrap`'in 20 mm DOI zaman yürümesini 49 ps'den 69 ps'ye şişirdiğini gösterir.
2. **2. Sıra — KS.1 SiPM koruyucu reçine/cam pencereleri + açısal Fresnel/PDE yansıması (`resin_index_p7` / `sipm_window_ks1_bracket` + `angular_fresnel_si`):** Gundacker 2020 Tablo 4'teki P7 (reçineli, 63 ps) vs P8 (bare, 58 ps) ölçümü +5 ps (+%8,6) farkını doğrudan kanıtlar; Şekil 17 eğimi (gözle okuma, **VARSAYIM**) etkin foton sayısının düşük olmasıyla aynı yöndedir ama bunu tek başına kanıtlamaz (Böl. 1.2); 3 mm'deki geniş açılı fotonları 20 mm'deki dar açılı fotonlardan 3–4× fazla etkileyerek iki yönlü hatayı doğru yönde düzeltir.
3. **3. Sıra — Gerçek çalışma aşırı geriliminde doğrudan + dış çapraz konuşma + %30 dalgalanmalı Cherenkov + `gauss_fit` + P9 iki bileşenli yükselme:** TM.14'te en büyük kaynaklı etkiyi veren çapraz konuşma yalnız 20 mm kötümserliği yüzünden elenmişti ve KS.1'deki gerçek $V_{\text{OV}} = 7,6\text{–}11,9\text{ V}$ değerleri TM.14 girdilerinin çok üstündedir. 20 mm optiği düzeltildiğinde bu bileşim hem 3 mm hem 20 mm'yi birlikte sınayabilir.

---

## Toplam aday sayısı (TM.12–TM.16) ve KS.6 zayıflığı

- **Denenen/kayıtlı toplam aday sayısı:** TM.12 (11 optik/pencere/duyarlık) + TM.13 (11 ayarlı tanı/karşı yüz) + TM.14 (15 ön kayıtlı aday) + TM.15/16 (12 ön kayıtlı aday) = **49** (ön kayıtlı sistematik adaylar: TM.14 15 + TM.15/16 12 = **27**). Çoklu sınama tehlikesi yüksektir.
- **KS.6 ikinci kullanım zayıflığı:** KS.6 denetim kümesi TM.14'ten sonra ikinci kez kullanılmaktadır ve tüm sapmaları önceden bilinmektedir. Bir aday S1–S4 ve A1–A3'ü geçse bile bu bir **doğrulama değil**, yalnızca görülmemiş bir **dördüncü kör sınama** ile sınanacak bir öneridir.

## Eksik ölçümler (TM.16'da `BULUNAMADI` çıkarsa ayırt edecek deney tarifleri)

1. **Meltmount'lu 3 ve 20 mm mutlak ışık toplama (LTE):** 2×2×3 ve 2×2×20 mm³ LSO:Ce:0,2%Ca, 3 kat Teflon, Meltmount ($n=1,582$), kalibreli PMT/fotodiyot (çapraz konuşmasız), hedef hassasiyet **≤%5**. (`ContactWrap` 0,789/0,446 ile hava aralıklı 0,63/0,49 optiklerini kesin ayırır.)
2. **Çalışma aşırı geriliminde çapraz konuşma (kristalsiz ve kristalli):** Gundacker 2020 Tablo 1 aşırı gerilimlerinde ($V_{\text{OV}} = 7,6\text{–}11,9\text{ V}$) ve KS.6 A–D'de ($38\text{ V}$) karanlık sayım $R(>1,5)/R(>0,5)$ oranı, kristal takılı ve takısız ayrı ayrı; hedef hassasiyet **±%2 mutlak**.
3. **Açısal PDE / silikon yansıtma ($0^\circ\text{–}60^\circ$, 420 nm):** Meltmount ve reçine kaplı FBK NUV-HD yüzeyinde geliş açısına göre bağıl PDE ve yansıtma; hedef hassasiyet **±%3**.
4. **20 mm derinlik-taramalı zaman kayması:** 2×2×20 mm³ LSO, Meltmount, Teflon, yandan kolime 511 keV ışın (1 mm dilim), derinliğe göre hem LCE hem ilk foton zaman kayması; hedef hassasiyet **±2 ps ve ±%3 LCE**.
