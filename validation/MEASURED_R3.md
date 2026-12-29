# MEASURED_R3 — Round 3 ölçüm doğrulaması: CV.3 eleştirel inceleme

Kapsam: `validation/run_measured_r3.py` → `validation/r3/results_r3.json` (CV.2, tek koşu). Eşik/pencere değişmedi.
Bu incelemede **kod değişmedi, yeni koşu yapılmadı** (gerçek kod hatası bulunmadı); bu yüzden "post-hoc" koşu yok.
Ölçülen sayım değerleri (counts sütunları) okunmadı; yalnız bin kenarları ve SHA-256 kontrol edildi.

## Sonuç özeti

| Kimlik | Durum | Neden |
|---|---|---|
| CV1-A (HPGe Th-228, A1 göreli / A2 mutlak verim) | NOT_EVALUATED | Geometri eki (kristal boyutu, ölü katman) kilitli değil; değerlendirilmiş Th-228 nükleer veri tablosu kaydedilmedi; depoda olay-bazlı kaskad toplamlı HPGe modeli yok |
| CV1-B (LYSO/NaI spektrum) | NOT_EVALUATED | CV.1'de şartları sağlayan açık veri bulunamadı |
| CV1-C (SiPM crosstalk/afterpulse) | NOT_EVALUATED | CV.1'de şartları sağlayan açık veri bulunamadı |

**FAIL yok.** Üç kalem de PASS/FAIL değil, değerlendirilmedi; bu bir "geçti" sayılmaz.

**Kör sınamaların doğrulama durumu** (yukarıdaki üç kalemden ayrıdır; ayrıntı ilgili bölümlerde):

| Kör sınama | Durum | Ölçütler |
|---|---|---|
| Birinci (KS.1 öngörü, KS.3 mühür; 11 LYSO/LSO noktası) | **FAIL** | K1 FAIL, K2 PASS, K3 PASS, K4 FAIL |
| İkinci (KS.4 öngörü, KS.5 mühür; 3 LGSO noktası) | **FAIL** | K1 FAIL, K2 FAIL, K3 FAIL |
| İkinci, BGO noktaları B1–B3 | ÖNGÖRÜLMEDİ | ölçüt dışı; karşılaştırma yok |
| Üçüncü (KS.6 öngörü, KS.7 mühür; 10 LYSO:Ce,Mg noktası) | **FAIL** | K1 PASS, K2 PASS, K3 FAIL, K4 FAIL |

## Eleştirel kontrol (birim / normalizasyon / bin / arka plan / verim)

Model koşulmadığı için karşılaştırılacak model-ölçüm çifti yok; kontroller veri düzeni ve ölçüt aritmetiği üzerindedir.

- **Veri bütünlüğü:** İki CSV'nin SHA-256 değeri `fetch_hades_th228.py` pinleriyle eşleşiyor (`data_sha256_ok: true`; yeniden hesaplandı: ilk 12 hane `0d8b59644…` ve `5608e2be7…`).
- **Bin yapısı (bağımsız elle kontrol):** her iki dosyada 475 bin, 0–3992 keV, boşluksuz/örtüşmesiz; genişlikler {8, 16, 24, 32} keV — README ve ön kayıtla tutarlı. Çizgi binleri: 238,6 → 232–248 (16 keV); 583,2 → 568–592 (24); 860,6 → 848–872 (24); 2614,5 → 2608–2624 (16). Sayımlar ham (canlı süre/bin genişliği normalizasyonu yok); ön kayıt net alanı toplam sayım olarak tanımlıyor, bu tutarlı, birim hatası yok. **Yan-bant arka plan interpolasyonu** bin genişliği değişken olduğu için sayımı genişlikle ölçeklemeden yapılırsa hata verir; model koşulurken sayım/keV'e çevirip yan bandı genişlikle ağırlıklamak gerekir (betik henüz bu aşamaya gelmedi).
- **Arka plan ölçeği:** 61 200 / 190 800 = 0,3208 doğru. Ancak ön kayıt kaynak süresini ölü zaman DAHİL, arka planı canlı süre olarak veriyor; oran bu yüzden ölü zaman kadar (ÖLÇÜLMEDİ) yanlı. Ön kayıt bunu zaten "bilinmeyen sistematik" olarak etiketledi.
- **Aktivite çürümesi (elle):** 87 kBq × 2^(−7,21/1,9116) = 6,37 kBq; README ≈ 6,3 kBq ile uyumlu (≈ %1).
- **Verim tanımı:** ε = N_net/(I_γ·A·t) ve t = 61 200 s üst sınır → ε_ölçüm ölü zaman kadar **alt sınırdır**; A2'deki ±%25 pay bunu kapsayacak şekilde kilitlenmiş. Mantık hatası yok.
- **Tasarım uyarısı (kod hatası değil, ön kayıt sınırlaması):** 238,6 keV'in bini (232–248) Ra-224 241,0 keV çizgisini (Iγ ≈ %4, yani 238,6 keV'in kabaca %9'u) de içerir; binler HPGe çözünürlüğünden (~2–3 keV) çok geniş olduğu için ayrılamaz. Bu, A1'in referans pikini (R(E)/R(238,6)) tüm oranlarda sistematik etkileyebilir. Eşik değiştirilmedi; model koşulursa 241,0 keV katkısı modele de eklenmeli. **Sınanmadı.**
- **Runner mantığı:** `cv1a()` ön koşullardan biri eksikse model/sayım okumadan NOT_EVALUATED döndürür; sonucu elle değiştirecek yol yok. Hata bulunmadı.

## FAIL olanlar
Yok. NOT_EVALUATED kalemlerin giderilmesi için gerekenler (hiçbiri sınanmadı):
1. CV1-A: EPJC 79 (2019) 978'den kristal boyutu/ölü katmanı ön kayda ek olarak kilitlemek; LNHB-DDEP/ENSDF Th-228 tablosunu SHA-256 ile kaydetmek; kaskad toplamlı Th-228 HPGe modeli yazmak.
2. CV1-B/C: şartlara uyan açık lisanslı veri bulunamadı; eşik gevşetilmedi.

---

## TM.3 — LYSO uçtan okumalı CTR vs Cramér-Rao alt sınırı (TM.2), tek koşu 2026-12-23

Ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK TM.3" (koşudan önce yazıldı). Koşu:
`cargo run --release -p df-engine-lod0 --example tm3_ctr_bound` → `validation/tm3/results_tm3.json` (486 ızgara noktası).
Koşudan önceki tek kod değişikliği: `fisher_per_pe` ızgara üst sınırı 400 k → 4 M hücre. Bu bir parametre değişikliği değil,
eski sınırla τ_d = 40 ns ve σ_SPTR = 30 ps için sınır hiç hesaplanamıyordu (`trivial`). Ölçüt ve aralıklar değişmedi.

| Kimlik | Ölçülen CTR | Model (alt sınır) | Durum |
|---|---|---|---|
| TM3-A — Yakymenko vd. 2025, DOI `10.26565/2312-4334-2025-4-71`, 2×2×3 mm³ LYSO + AFBR-S4N44P014M | 226,86 ps FWHM | merkez **77,3 ps** (N = 3974 pe, `numeric_fisher`) | **C1 PASS** |
| TM3-B — ikinci yayımlanmış ölçüm | ÖLÇÜLMEDİ | ÖLÇÜLMEDİ | **NOT_EVALUATED** |

- **C2 tahmin aralığı (raporlanır):** 486 noktanın hepsi sayısal; CTR alt sınırı **44,8 – 180,1 ps**. Ölçümü aşan nokta **0/486**,
  yani taranan parametre bölgesinin hiçbiri ölçümle dışlanmıyor. Uç noktalar: en düşük (τ_d 36, τ_r 0, σ 30 ps, LY 40 k, LCE 0,60,
  PDE 0,54; N = 6623), en yüksek (τ_d 44, τ_r 0,10, σ 80 ps, LY 25 k, LCE 0,30, PDE 0,45; N = 1725).
- SPTR σ başına aralık: 30 ps → 44,8–133,4; 50 ps → 57,8–154,1; 80 ps → 73,1–180,1 ps.
- Ölçüm / merkez sınır oranı **2,93** (eşik yok). Sınır; elektronik gürültü, eşik, bant genişliği, DOI optik geçiş yayılması,
  crosstalk ve DCR içermez. Aradaki fark bu eksik terimlerle uyumlu ama bu görevde **sınanmadı**.

**Eleştirel notlar**
- C1 zayıf bir sınamadır: alt sınırın ölçümün altında kalması gerekir ama yeterli değildir. Model, ölçülen CTR'yi bu görevde **öngörmüyor**.
  CTR'nin tam öngörüsü `e_ctr_lyso` (tam LOD-0) kıyasındadır ve o da aynı makaleyi kullanır, yani TM3-A bağımsız veri değildir.
- LYSO τ_r, τ_d, LY ve LCE için DOI'li kaynak okunamadı; bu yüzden tarandılar. PDE/SPTR kütüphanedeki veri sayfası kaydından alındı,
  çevrimiçi doğrulanmadı. CRLB kaynağı doğrulandı: Seifert, van Dam, Schaart, Phys. Med. Biol. 57 (2012) 1797-1814, DOI `10.1088/0031-9155/57/7/1797` (bkz. TM.2).
- Görevin "en az iki yayımlanmış ölçüm" şartı **karşılanmadı**: TM3-B için web/PubMed/`fetch_allowed.py` izni yoktu, parametreler
  hafızadan yazılmadı.

---

## TM.4 — ikinci LYSO CTR ölçümü (Nadig vd. 2023), tek koşu 2026-12-23

Ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK TM.4" (koşudan önce yazıldı, **KÖR DEĞİL**: ölçülen CTR önceden biliniyordu).
Kilit dosya `validation/tm4/criteria_tm4.json` (SHA-256 `51ee4e12…ba505`, koşu sonrası yeniden hesaplandı, eşleşti).
Koşu: `cargo run --release -p df-engine-lod0 --example tm4_ctr_validate` → `validation/tm4/results_tm4.json` (özet; ızgara yazılmadı).
Kaynak: DOI `10.1088/1361-6560/acbde4`, CC BY 4.0; değerler görev metninden, makale bu oturumda yeniden okunmadı.
Model ayarlanmadı; ölçüt, aralık, kod koşudan sonra değişmedi.

| Nokta | Ölçülen CTR | C1: CRLB merkez (sınır) | C1 | C2: tam benzetim merkez | C2 köşe aralığı | C2 |
|---|---|---|---|---|---|---|
| A: 2×2×3 Teflon | 67 ± 2 ps | **82,3 ps** (≤ 69) | **FAIL** | 100,1 ps (+%49,4) | 73,7–162,4 (ölçümü İÇERMİYOR) | **FAIL** |
| B: 3×3×19 Teflon | 108 ± 2 ps | 100,7 ps (≤ 110) | **PASS** | 124,9 ps (+%15,6) | 91,2–346,3 (içeriyor) | **PASS** |

Genel C2: **NOT_PASS** (iki nokta da PASS gerekirdi). N (merkez): A 4625 pe, B 3084 pe.

**A için FAIL — olası neden (hiçbiri sınanmadı):**
- C1 FAIL: alt sınır ölçümü aşıyor, yani merkez girdilerle ölçülen 67 ps fiziksel olarak ulaşılamaz. Sınır modeli (TM.2) doğrulanmış
  bir Cramér-Rao hesabı olduğundan en olası neden girdidir: toplanan foto-elektron sayısı (LY·LCE·PDE) ya da etkin SPTR merkezde
  gerçekten olandan kötü. 128 köşenin yalnız 10'unda sınır ≤ 69 ps (en düşük 61,4 ps), yani ölçüm ancak LY, LCE, PDE'nin
  üst ve SPTR/τ_d'nin alt uçlarında tutarlı. LCE (makalede yok, 0,45 varsayıldı) en belirsiz girdidir. Köşe başına hangi girdinin
  belirleyici olduğu **sınanmadı**. Alternatif: τ_r = 176 ps ölçümü ışık taşınmasını içerdiği için tek üstel yükselme olarak modellemek.
  Bu, gerçek taşıma dağılımından farklı olabilir; **sınanmadı**.
- C2 FAIL: benzetim CRLB'nin ~1,22 katı (100,1 / 82,3). Fark (CFD %2 kestirici, darbe şekli 0,2/2 ns varsayımı, 3 GHz) tahmin
  edilmiş değil, **sınanmadı**; sensör darbesi 37 V'ta ölçülmedi (ÖLÇÜLMEDİ). Gürültü sıfır olduğundan gürültü bu farkı açıklamaz.
  Hangi kestirici (LE/CFD, eşik) makalede kullanıldı bilinmiyor.

**B için PASS — eleştirel not:**
- C1 B'de ölçümün yalnız %7 altında; 96/128 köşede sınır ölçümü aşıyor, yani PASS merkez seçimine duyarlı.
- C2 köşe aralığı 91–346 ps çok geniş (τ_r üst ucu 0,6 ns, kaynaksız); ölçümün aralıkta olması zayıf bir sınamadır. Merkezdeki %15,6 sapma %25 eşiği içinde ama
  merkez, 19 mm için iyimser olduğu önceden belirtilen τ_r = 0,176 ns ve LCE = 0,30 kaynaksız varsayımlarına dayanır.
- Motor DOI kaynaklı olay-bazlı zaman kaymasını modellemiyor; B'nin PASS olması DOI'nin doğru modellendiği anlamına gelmez. Bu eksikliğin etkisi **ölçülmedi**.

**Genel:** iki noktanın sonucu birbirine ters (A FAIL, B PASS); modelin "bağımsız ölçümü öngördüğü" iddia edilemez. TM3-B artık NOT_EVALUATED
değil, ama "ikinci ölçümle doğrulandı" demek için A'nın FAIL'i çözülmeli. Not edilen sınırlar: tek makale, 2 nokta, ön kayıt kör değil,
gürültü/crosstalk/DCR/doygunluk modelde yok, parametrelerin çoğu makalede olmadığı için taramadan geliyor.


---

## TM.5 — post-hoc: A noktası (2×2×3, 67 ps) C1 FAIL nedeni, tek koşu 2026-12-23

**Hepsi post-hoc.** TM.4 sonucu bilinerek yazıldı; ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK TM.5" (koşudan önce). Kilit
`validation/tm5/criteria_tm5.json` (SHA-256 `a8e344…1df7`); TM.4 kilidi (`51ee4e12…ba505`) koşu sonrası yeniden hesaplandı, değişmedi.
TM.4 ölçütü, sonucu ve kilidi değiştirilmedi; model ölçüme ayarlanmadı. Koşu: `cargo run --release -p df-engine-lod0 --example tm5_postmortem`
→ `validation/tm5/results_tm5.json`. Kod: `timing_crlb.rs` `fisher_per_pe_mix`/`time_resolution_bound_mix` (çok üstelli yükselme + anlık oran);
ağırlık 1 iken eski API ile bit-düzeyinde aynı, eski kodla kaydedilmiş 3 değere 1e-12 ve bağımsız yamuk-kuadratüre %2 içinde uyuyor (testler geçti).
Hipotez değerleri görev metninden aktarıldı (Nadig Tablo 3 dahil); makale yeniden okunmadı.

CRLB CTR [ps] (merkez girdiler TM.4'ten; yalnız belirtilen girdi değişir). Tam benzetim = TM.4 ile aynı model, yalnız merkez, ölçümden sapma.

| Senaryo | N (pe) | A CRLB | A ≤69 / ≤67 | A tam benz. (sapma) | B CRLB | B tam benz. (sapma) | B bozuldu mu* |
|---|---|---|---|---|---|---|---|
| base (TM.4) | 4625 / 3084 | 82,3 | hayır / hayır | 100,1 (+%49) | 100,7 | 124,9 (+%15,6) | hayır |
| H1 çift üstel | 4625 / 3084 | 69,8 | hayır / hayır | SINANAMAZ | 85,5 | SINANAMAZ | CRLB'ye göre hayır |
| H2 SPTR 28,45 ps | 4625 / 3084 | 81,0 | hayır / hayır | 99,7 (+%49) | 99,2 | 124,5 (+%15,3) | hayır |
| H3 üst köşe (40k; 0,70; 0,63) | 9014 | 58,9 | evet / evet | 71,5 (+%6,7) | 58,9 | 71,5 (**−%33,8**) | **EVET** |
| H3 orta (37,25k; 0,50; 0,585) | 5568 | 75,0 | hayır / hayır | 90,8 (+%35,6) | 75,0 | 90,8 (−%15,9) | hayır |
| H1+H2 | 4625 / 3084 | 68,1 | evet / hayır | SINANAMAZ | 83,4 | SINANAMAZ | CRLB'ye göre hayır |
| H2+H3 üst | 9014 | 58,0 | evet / evet | 71,3 (+%6,3) | 58,0 | 71,3 (−%34,0) | **EVET** |
| H2+H3 orta | 5568 | 73,8 | hayır / hayır | 90,5 (+%35,1) | 73,8 | 90,5 (−%16,2) | hayır |
| H1+H3 üst | 9014 | 50,0 | evet / evet | SINANAMAZ | 50,0 | SINANAMAZ | tam benz. sınanamaz |
| H1+H2+H3 üst | 9014 | 48,8 | evet / evet | SINANAMAZ | 48,8 | SINANAMAZ | tam benz. sınanamaz |
| H1+H2+H3 orta | 5568 | 62,1 | evet / evet | SINANAMAZ | 62,1 | SINANAMAZ | tam benz. sınanamaz |

\* Önceden tanımlı: B için CRLB > 110 ps ya da tam benzetim merkez sapması > %25. Hiçbir senaryo B'nin CRLB'sini 110 ps üstüne çıkarmadı.

**H3 3×3×3 ızgara** (LY × LCE × PDE, 27 nokta): taban yükselme/SPTR ile A'da sınır 58,9–104,7 ps, ≤69 ps olan 9, ≤67 ps olan 8 nokta;
H1+H2 ile 48,8–86,7 ps, ≤69 olan 18, ≤67 olan 17 nokta. B: sınır aynı aralık (aynı N); ≤110 ps 27/27.
**Not:** A ve B'nin merkez girdileri yalnız LCE'de ayrılır; H3 mutlak değerleri ikisine de uygulandığı için A ve B'de **aynı** N ve aynı sonuç çıkar.

**H4 — gereken değer (kaynak YOK, Cherenkov verimi iddiası değil):** sınırı 67 ps'ye indirmek için gereken anlık foto-elektron sayısı N_p:
A: base ≈ 4 (oran %0,086), H1 ≈ 3, H2 ≈ 3, H1+H2 ≈ 3, H3 orta ≈ 4, H3 üst / H1+H3 / H1+H2+H3 için 0 (zaten ≤ 67). B: base ≈ 4 (%0,13), H3 orta ≈ 4.
Bisection ~%1 çözünürlükte, küçük tamsayılarda ±1. **Dikkat:** bu değer yalnız CRLB'nin ideal kestiricisi içindir (anlık fotonları ayırt edebilen en iyi
kestirici). CFD/LE gibi gerçek bir kestirici bunu kullanamaz; tam benzetimde anlık foton olmadığından gereken sayı bu kestirici için ÖLÇÜLMEDİ ve çok daha büyük olacaktır.
Dolayısıyla "4 foton yeter" okunmamalı.

**Hangi açıklama veriyle uyumlu (doğrulama değil):**
- **H3 (toplanan foto-elektron sayısı)** A'nın C1 FAIL'ini tek başına kapatan tek hipotezdir (üst köşe: 58,9 ps; orta nokta yetmez: 75,0 ps) ve A'nın tam benzetimini %6,7'ye indirir.
  Ama aynı değerler B'yi bozar (tam benzetim 71,5 ps, ölçüm 108 ps, −%33,8): **A'yı düzeltip B'yi bozuyor**. Üstelik üst köşe LCE 0,70 ve PDE 0,63 kaynaksız, 19 mm kristal için LCE 0,70 pek olası değil.
  H3'ün A'ya özel (LCE_A > LCE_B) uygulanması B için TM.4 merkezini (LCE 0,30) korur ve çelişmez, ama LCE_A için ölçüm yok: bu, ölçüme ayar çekmek olurdu, **sınanmadı**.
- **H1 (çift üstel yükselme)** tek başına yetmez: A 82,3 → 69,8 ps (limit 69'un hemen üstünde; ortalama yükselme 146 ps < 176 ps ve 26 ps'lik hızlı bileşen sınırı düşürür).
  H1+H2 ile 68,1 ps: C1 limitini (69) geçer, 67'yi geçmez. Tam benzetim çift üstel yükselmeyi desteklemediği için H1'in C2 etkisi **SINANAMADI**.
  B'de H1 sınırı 85,5 ps'ye çeker (ölçüm 108), B'yi CRLB açısından bozmaz.
- **H2 (içsel SPTR 67 ps)** ihmal edilebilir: 82,3 → 81,0 ps (A), 100,7 → 99,2 (B). FAIL'i açıklamaz.
- **H4:** CRLB'ye göre birkaç anlık foto-elektron sınırı 67 ps'nin altına indirir (yukarıdaki uyarıyla); bunun gerçek CTR'ye yansıyıp yansımadığı **sınanamadı**, kaynak yok.
- A'yı 67 ps'nin altına yalnız H3 üst köşe ve H3 içeren H1/H2 kombinasyonları indirir (H1, H2 ve H1+H2 tek başına indirmez). Girdiler (LCE, PDE, LY) ölçümden ayrılamaz: birden çok girdi aynı etkiyi verir, yani hangisinin gerçek olduğu bu veriden **çıkarılamaz**.

**Sınanamayanlar:** H1'in tam benzetimdeki etkisi; anlık fotonların gerçek kestirici (CFD) üzerindeki etkisi; LCE_A, LCE_B, PDE(37 V) için gerçek değerler;
DOI zaman kayması, gürültü, crosstalk, DCR, doygunluk (modelde yok); kestirici türü (makalede bilinmiyor). Tam benzetim merkezi A'da en iyi durumda bile CRLB'nin ~1,2 katı;
bu fark (kestirici + darbe şekli varsayımı) ayrıca **açıklanmadı**.


---

## TM.7 — LCE ve optik geçiş dağılımı optik girdilerden hesaplandı, CTR öngörüldü (2026-12-24)

**KÖR DEĞİL.** Ölçülen CTR (67 ± 2 ve 108 ± 2 ps) ve TM.4–TM.6 sonuçları kilitten önce biliniyordu. Ön-kayıt: `PRE_REGISTERED_CRITERIA_R3.md` EK TM.7
(kilit `validation/tm7/criteria_tm7.json`, SHA-256 `414a4d88…97bc9`, koşudan önce). LCE CTR'ye bakılarak seçilmedi: optik koşu ölçümü hiç okumaz.
Tek koşu: `cargo run --release -p df-optics --example tm7_lce` → `validation/tm7/optics_tm7.json`, sonra
`cargo run --release -p df-engine-lod0 --example tm7_ctr` → `validation/tm7/results_tm7.json` (özet).

**Motor değişikliği (`crates/df-optics`):** açık Teflon sarım (hava aralığı + pürüzlü kristal–hava arayüzü + Lambert yansıtıcılık R), bulk Rayleigh saçılması
ve ayrı bağlama indisi (Meltmount 1,582) eklendi; `SimOptions` ile, eski `simulate` aynen (varsayılan seçeneklerle bit-düzeyinde aynı olduğu testle doğrulandı).

**Doğrulama testleri (`crates/df-optics/tests/tm7_validation.rs`, 7/7 geçti):**
- Emilimsiz + R = 1: soğurulan = kaçan = 0; tüm fotonlar sensöre ulaştı (A ve B, temaslı/hava aralıklı/pürüzlü/saçılmalı). Cilalı (σ_α = 0) hava aralığında
  TIR yönleri korur, fotonların bir kısmı (~%17) sonsuza dek hapsolur; bu fizikseldir, bütçe ikiye katlanınca sayı istatistik içinde aynı kaldı.
- Bağımsız sınır: R = 0, eşleşmiş bağlama ⇒ LCE = yüzün ortalama katı açı oranı (ayrı sayısal kareleme); A ve B için 4σ + %1 içinde uyuştu.
  (İlk denemede B için kareleme kaba kaldı (%6,5 sapma), kareleme sıklaştırılınca geçti; model değişmedi.)
- Yakınsama: LCE(N) 1/√N ile; 12 tohumun dağılımı binom hatasıyla uyumlu.
- Aynı tohum ⇒ aynı sayımlar ve histogramlar; farklı tohum farklı. R ve L_abs arttıkça LCE artar.

**Hesaplanan LCE (merkez, 2·10⁶ foton, istatistik hatası ~0,0003) ve 64 köşe aralığı (2·10⁵ foton):**

| Nokta | LCE merkez | LCE aralığı (64 köşe) | geçiş ortalama / q50 / q90 / q99 [ns] (merkez) | emilen | `step_limit_lost` |
|---|---|---|---|---|---|
| A 2×2×3 | 0,818 | 0,478 – 0,946 | 0,073 / 0,040 / 0,182 / 0,390 | 18,2 % | 0 |
| B 3×3×19 | 0,658 | 0,148 – 0,873 | 0,257 / 0,201 / 0,554 / 1,084 | 34,2 % | 0 |

Kütüphanenin `analytic_rough_teflon` LUT kaydıyla çapraz kontrol (ölçüt dışı): A 0,854, B 0,573. TM.4–TM.5'te varsayılan merkez LCE 0,45 (A) ve 0,30 (B) idi; hesap ikisini de **yukarı** çekti (A/B oranı 1,24).

**CTR öngörüsü (tam benzetim, CFD %2, N = 0,511·LY·LCE·PDE, hesaplanan geçiş dağılımı, tek üstel yükselme 0,070 ns):**

| Nokta | N merkez | CTR merkez [ps] | 2⁷ köşe aralığı [ps] | ölçülen [ps] | sapma | ölçüm aralıkta | merkez ≤ %25 | C2 |
|---|---|---|---|---|---|---|---|---|
| A 2×2×3 | 8404 | 67,7 | 51,5 – 125,8 | 67 ± 2 | +%1,0 | evet | evet | **PASS** |
| B 3×3×19 | 6767 | 100,0 | 80,0 – 253,4 | 108 ± 2 | −%7,4 | evet | evet | **PASS** |

**Genel C2: PASS (iki nokta da).** CRLB: iki nokta için **NOT_EVALUATED** (geçiş dağılımının kuyruğu, A'da 1,4 ns ve B'de 3,4 ns, motorun sayısal Fisher ızgarasının izin verdiği ~0,7 ns'yi aşıyor ve yöntem `trivial` döner; kuyruk kesilerek hesap yapılmadı, çünkü kesme alt sınırı geçersiz kılar). Bu yüzden sınır bu görevde **ÖLÇÜLMEDİ**.

**Bu PASS'i nasıl okumalı (aşırı iddia yok):**
- Etiket **kör değil**; ölçümler biliniyordu. Parametre ayarı yapılmadı, ama kilitteki merkez seçimleri (R = 0,95 ve σ_α = 0,20 ve hava aralığı: kütüphane başlığı) önceden yazıldı.
- Aralık ölçümü içeriyor ama aralıklar geniş (A 51–126, B 80–253 ps; LCE aralığı B'de 0,15–0,87); bu yüzden "aralıkta" ölçütü zayıf. Belirleyici olan merkez sapması (A +%1,0, B −%7,4).
- Optik girdilerin çoğu **kaynaksız**: emilim uzunluğu, saçılma uzunluğu, Teflon yansıtıcılığı, yüzey pürüzü ve hava aralığı. Bunlar taranıp merkezde bir değere sabitlendi; LCE bu girdilerden güçlü etkilenir (A 0,48–0,95, B 0,15–0,87). LCE'nin doğru olduğu bu çalışmayla **gösterilmedi**, yalnız ölçümle çelişmeyen bir merkez çıktığı gösterildi.
- B için gama etkileşim derinliği (DOI) ve ona bağlı zaman kayması modelde yok; hacimde uniform yayılım varsayıldı. B'nin sonucu bu yüzden iyimser olabilir. SiPM pencere/epoksi, dalga boyu bağımlılığı (Meltmount dispersiyonu dahil) ve Teflon sarım aralığı da modelde yok.
- **Sapma:** görev "TM.6 çift üstel yükselme, çıplak kristal değerleri" istedi. Çıplak kristal çift üstel değerleri depoda yok ve makale okunamadı; **ÖLÇÜLMEDİ**. Teflonlu 26/266 ps değerleri taşımayı içerdiği için iki kez sayılmasın diye kullanılmadı; yerine tek üstel 0,070 ns (kütüphane kaydı, atıfsız; aralık 0–0,176 ns) kullanıldı. Yükselmenin çift üstel olmasının etkisi **sınanmadı**.
- 2⁷ köşe aralığı optik durumu yalnız iki uçla (LCE_min, LCE_max köşesi; yalnız LCE'ye göre seçildi) temsil eder; 12 eksenli tüm köşe kümesi değildir.
- TM.5/TM.6 bulgusuyla uyum: TM.6'da LCE 0,45 ile A'nın merkez tam benzetimi 100,7 ps idi (CRLB 82,3). Burada LCE 0,82 ile 67,7 ps çıktı; yani TM.5'in "belirleyici girdi LCE" tespiti hesaplanan LCE ile tutarlı, ama tek başına nedensel olduğu (SPTR, yükselme ve geçiş şekli aynı etkiyi verebilir) bu veriden **çıkarılamaz**.

---

## TM.8 — kaynaklı optik girdiler, gama derinliği (DOI), makale kestiricisi, CRLB kuyruğu (2026-12-24)

**POST-HOC, KÖR DEĞİL.** Ölçülen CTR (67 ± 2 ve 108 ± 2 ps) ve TM.4–TM.7 sonuçları kilitten önce biliniyordu. Hiçbir parametre CTR ölçümüne göre seçilmedi; her girdi kaynaklı, kaynaksız-taranan veya fizik gerekçesiyle önceden yazıldı.
Kilit: `validation/tm8/criteria_tm8.json` (SHA-256 `936b9781…eeb`) + `validation/tm8/xcom_lyso.json` (`c941624c…7f9fa8`), koşudan önce. Tek koşu:
`python scripts/tm8_fetch_xcom_lyso.py` → `cargo run --release -p df-optics --example tm8_lce` → `cargo run --release -p df-engine-lod0 --example tm8_ctr` → `validation/tm8/results_tm8.json`, `validation/tm8/optics_summary_tm8.json`
(büyük geçiş histogramları `target/tm8/` altında, depoya girmez).

**(1) Optik girdiler.** PTFE yansıtıcılığı 440 nm: 1 kat 0,850; 2 kat 0,926; 4 kat 0,944; 8 kat 0,962 (Janecek, LBNL 2012, osti.gov/servlets/purl/1184400, Bölüm IV.C; değerler görev metninden aktarıldı, osti.gov izinli listede olmadığı için yeniden okunamadı).
3 kat için tabloda değer yok: 2 ve 4 kat arası **doğrusal ara değer** 0,935 kullanıldı (ölçüm değil, interpolasyon); aralık [0,926; 0,944] (komşu kat sayıları). 440 nm ile LYSO tepe 420 nm arasında uyumsuzluk var.
LYSO n = 1,82 (420 nm), soğurma uzunluğu 40 cm, hacim saçılması ihmal (arXiv:1807.03457, Bölüm 2.2; **benzetim girdisi, ölçüm değil**). Yüzey pürüzlüğü (σα 0–0,20) ve hava aralığı için kaynak bulunamadı: taramada kaldı.
Eski kaynaksız değerler **eski** olarak işaretli (kilit dosyasında): n 1,81, L_abs 420 mm [100–1000], Rayleigh 200 mm [100–10000], R 0,95 [0,90–0,99].

**(2) Gama etkileşim derinliği.** 511 keV gama kristal ekseni boyunca −Z (sensörün karşı) ucundan girer; ilk etkileşim derinliği kesilmiş üstel yoğunluk, μ = **0,8186 cm⁻¹** (NIST XCOM, LYSO kütle kesirleri, ρ = 7,1; toplam, tutarlı saçılma dahil; depodaki `library/scintillators/lyso_ce/tables/mu_*.csv` Geant4 değerleridir, XCOM değil, kullanılmadı). Olay başına derinlik örneklenir; N ~ Poisson(E·LY·LCE(d)·PDE), geçiş dağılımı o derinlik diliminden, zaman damgasına d/c eklenir (A 6, B 19 dilim, dilim başına 3·10⁵ foton). Yalnız ilk etkileşim; yan yüzeyden kaçış ve Compton-sonra-soğurma yok.
Optik: LCE (tekdüze) merkez A 0,782, B 0,623; 8 köşe aralığı A 0,500–0,800, B 0,206–0,646 (TM.7: A 0,818, B 0,658; B min köşesinde LCE derinliğe 0,07→0,59 arası güçlü bağlı).

**(3) Kestirici.** Birincil = makaledeki gibi **lider kenar, eşik taramasının en iyisi** (eşik k·tek-fotoelektron genliği, k ∈ {0,5…64}; en iyi k ayrı seçim olay kümesinde (başka tohum) seçilip bağımsız olay kümesinde değerlendirildi); ikinci = CFD %2 (TM.4 kilidi). Varsayılan seçim fizik gerekçesiyle, ölçüme bakmadan yazıldı (kilit `estimator.default_rationale`).

**Sonuç (C2: ölçülen 2⁷ köşe aralığında VE |merkez−ölçülen|/ölçülen ≤ 0,25):**

| Nokta | model | LED-en-iyi merkez [ps] (k) | sapma | 2⁷ köşe aralığı [ps] | CFD merkez [ps] | CFD sapma |
|---|---|---|---|---|---|---|
| A 2×2×3 (67 ± 2) | DOI kapalı | 62,4 (3) | −%6,8 | 44,5 – 110,3 | 68,1 | +%1,6 |
| A | **DOI açık (birincil)** | **62,3 (2)** | **−%7,0** | 44,6 – 109,4 | 68,9 | +%2,8 |
| A | yalnız optik DOI (uçuş yok, bilgi) | 62,1 (3) | −%7,3 | — | 68,5 | +%2,2 |
| A | DOI açık, giriş sensör yüzünden (bilgi) | 63,8 (3) | −%4,8 | — | 69,9 | +%4,3 |
| B 3×3×19 (108 ± 2) | DOI kapalı | 96,6 (6) | −%10,5 | 80,9 – 216,5 | 98,0 | −%9,2 |
| B | **DOI açık (birincil)** | **103,6 (6)** | **−%4,1** | 88,5 – 505,1 | 101,9 | −%5,7 |
| B | yalnız optik DOI (uçuş yok, bilgi) | 133,0 (16) | +%23,2 | — | 131,6 | +%21,8 |
| B | DOI açık, giriş sensör yüzünden (bilgi) | 186,7 (32) | +%72,9 | — | 192,2 | +%78,0 |

**Birincil C2: PASS (iki nokta da).** CFD için de PASS (A +%2,8, B −%5,7). DOI etkisi: A'da yok denecek kadar (62,4 → 62,3); B'de +%7 (96,6 → 103,6). Yalnız optik DOI B'yi 133 ps'ye bozar; gama uçuş süresi bunu büyük ölçüde geri alır (derindeki gama sensöre yakın, optik yol kısa ama gama geç gelir: iki etki ters işaretli), yani ikisi **birlikte** hesaplanmalıdır. Girişin sensör yüzünden olması B'yi 187 ps'ye bozar: sonuç giriş yönü varsayımına duyarlıdır (kilitteki birincil varsayım: sensörün karşı ucu).

**(4) CRLB, uzun geçiş kuyruğu.** `timing_crlb.rs`'e uyarlamalı Gauss–Legendre integrali eklendi (analitik Gauss-yumuşatılmış yoğunluk, son optik kutudan sonra kapalı-form üstel kuyruk; **kuyruk kesilmedi**, ızgara boyutundan dolayı `trivial` dönmez). Artık iki nokta için değerlendirildi (merkez durum, DOI kapalı, bilgi, ölçüt değil): A **57,9 ps** (N = 8039), B **87,3 ps** (N = 6403); `method = adaptive_fisher`. Benzetilen CTR'ler (62,4 ve 96,6 ps, DOI kapalı) sınırın üstünde, tutarlı. Doğrulama (`cargo test -p df-engine-lod0`, 82 test geçti): kapalı form (tümü prompt ⇒ I = 1/σ²), bağımsız kuadratür (≤ 5·10⁻⁴), eski ızgara yöntemi (≤ %0,5; ızgara prompt deltasını tek hücreye koyduğu için ~%0,3 sapar, kuadratürle uyuşan uyarlamalı sonuçtur), kaba sabit 2σ ızgara (≤ 10⁻⁶ / 2·10⁻³ uzun kuyruk), erfc referans değerleri, veri işleme eşitsizliği (optik geçişli I ≤ geçişsiz I), 3000 kutulu 45 ns kuyruk.

**(5) Nadig 2023 iki nokta yeniden hesaplandı** (yukarıdaki tablo): birincil kestirici ve DOI açık ile A 62,3 ps (−%7,0) ve B 103,6 ps (−%4,1); TM.7 (CFD, DOI yok, kaynaksız optik): A 67,7 (+%1,0) ve B 100,0 (−%7,4). Sonuç **post-hoc, kör değil**. A için sapma TM.7'ye göre **kötüleşti** (|%1,0| → |%7,0|), B için iyileşti (|%7,4| → |%4,1|); iki nokta da %25 içinde.

**Sınırlar (aşırı iddia yok):**
- Aralıklar çok geniş (B DOI açık 88–505 ps; LCE_min köşesi derinliğe aşırı bağlı), bu yüzden "aralıkta" ölçütü zayıf; belirleyici merkez sapmasıdır. Her ikisi de ölçümün altında kalan LED merkezi, yeni parametre ayarı için gerekçe değildir.
- Elektronik gürültü modelde yok (`noise_rms_mv = 0`, TM.4 kilidi): gerçek gürültülü en iyi eşik **ÖLÇÜLMEDİ**.
- Hâlâ kaynaksız: yüzey pürüzü, hava aralığı, yükselme (0,070 ns kütüphane kaydı; çıplak kristal çift üstel değerleri bulunamadı, etkisi **sınanmadı**), SPTR/LY/PDE aralıkları (TM.4 kilidi). Tek dalga boyu, dispersiyonsuz; SiPM pencere/epoksi ve sarım aralığı yok. 3 katın 0,935 değeri ara değerdir.
- LED-en-iyi eşik seçimi benzetim içinde (ölçüme değil) yapıldı; seçilen k değerleri 2–32 aralığında dağıldı.
- Doğrulama betiği `verify_dfpub.py --base 79e04ee` çalıştırılamadı (kabuk izni): `cargo test -p df-engine-lod0 --lib` ve clippy/fmt elle koşuldu; tüm çalışma alanı testi **ÖLÇÜLMEDİ**.

## KS.2 — KS.1 öngörü dosyası birleştirildi (kör sınama adım 1, MÜHÜR AÇILMADI)

- `validation/ks1/predictions_ks1.json` birleştirildi: 11 CTR noktası (P1–P11) + L1, L2, L3. Model commit kimliği `27e33b0debbfe8efc940f73130371d7cf08e5f8f`, tohum 20230224, mühür özeti `c9fd3dbb3aeeabda21041febd8683bfce999462e67c94fce5659f752b2983fd7`.
- SHA-256 (predictions_ks1.json): `b96642371a40b1b38a9a86ece493b33f5502a996b3bb29beb2ec4fc37e9b15fc`
- Kilitli dosyalar, tohum, çekiliş ve olay sayıları, model ve girdiler değişmedi. Ölçülen değerler aranmadı, karşılaştırma yapılmadı, PASS/FAIL yazılmadı: K1–K4 **MÜHÜR AÇILMADI**.
- `ks1_ctr` her nokta için `target/ks1/point_<id>.json` yazar, hazır noktayı yeniden koşmaz. Nokta akışı yalnız (tohum, nokta kimliği)'ne bağlıdır; test `point_stream_is_order_independent`. P1–P3 merkezleri `.agent/ks1_run.log` ile aynı (60,4616; 58,3691; 68,1283).
- P1–P3 ara dosyadan okundu; sıfırdan yeniden koşuları bu oturumda **ÖLÇÜLMEDİ** (dosya silme izni yok).

---

## CV.4 — CV1-A HPGe (GD00B / B00000B), tek koşu 2026-12-24: **FAIL**

Ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK CV.4" (sayım sütunları okunmadan önce yazıldı; geometri `validation/r3/GEOMETRY_ADDENDUM.md`, nükleer veri `validation/r3/nuclear_data_th228.json`).
Model: `df_engine_lod0::hpge_cascade` (olay bazlı kaskad toplamı, 5×10^7 olay/çıktı). Koşu: `python validation/run_measured_r3.py` → `validation/r3/results_r3.json`. Koşudan önce doğrulama kapıları geçti
(`cargo test --release -p df-engine-lod0 --lib hpge_cascade`, 8/8: enerji korunumu, Ge için 300 keV/1 MeV/2 MeV Beer-Lambert sınırı, Al NIST zayıflaması, kaskad kapalıyken tek hat verimi, türetilen Tl-208 beslemesi, etkin hacim 0,8805 vs Tablo 9 0,880, pencere tahmincisi).
Hiçbir eşik, pencere veya parametre sonuçtan sonra değişmedi.

| Ölçüt | Durum | Ayrıntı |
|---|---|---|
| A1 (göreli verim, ±%15) | **NOT_EVALUATED** | referans piki 238,6 dışlandı: arka plan çıkarımı 1,54×10^6 > net 1,41×10^6 × %30 (ön kayıt dışlama kuralı) |
| A2 (mutlak verim, ±%25) | **FAIL** | model/ölçüm − 1: 583,2 → +0,97; 2614,5 → +0,92; 238,6 → +3,90 (dışlandı, bilgi); 860,6 dışlandı (arka plan %92 > %30) |
| Genel | **FAIL** | A2 FAIL |

- Net alan (ölçülen, ± istatistik): 583,2 = 863 400 ± 1 240; 2614,5 = 279 450 ± 560; 238,6 = 1 409 700 ± 2 300 (dışlandı); 860,6 = 92 330 ± 550 (dışlandı).
- Model, bozunma başına net: 238,6 = 0,017907; 583,2 = 0,004422; 860,6 = 0,000473; 2614,5 = 0,001394 (istatistik < %0,1).
- **Tarama (merkez + tek tek):** A2 en kötü sapma 0,73 (aralık 10 mm) … 1,09 (aralık 3 mm); plaka 1–3 mm, aralık 3–10 mm, n+ 0,89–1,19 mm ve Tl-208 dalı ±0,001 değişkenlerinin **hiçbirinde A2 geçmedi**. Geometri belirsizliği farkı kapatmıyor.
- Duyarlılık (`counts_before_qc`): A1 ve A2 NOT_EVALUATED (≥ 3 pik dışlandı).
- **Post-hoc, sınanmamış gözlem (ölçüt değil):** yüksek enerjili üç pikte model/ölçüm oranı ≈ 1,92–1,98 (hemen hemen sabit), 238,6 keV'de ≈ 4,9. Sabit çarpan ölü zaman / canlı süre, aktivite veya QC kaybıyla,
  düşük enerjide ek düşüş modellenmeyen soğurucu (kaynak kapsülü, tutucu, kriyostat) ile uyumlu olabilir; bunlar bu görevde **ÖLÇÜLMEDİ**. Model bu veriyi öngöremedi; ayar yapılmadı.
- Modelin bilinen sınırları (ön kayıtta): X-ışını/iç dönüşüm yok, elektron yerel, K-flüoresan kaçışı yok, ölü katman tam ölü, kaynak kapsülü ve kriyostat yan duvarı yok, 41 mm'nin plaka mı kristal yüzü mü olduğu README'ye göre alındı.

---

## KS.3 — KS.1 mührü açıldı (kör sınama adım 2): **FAIL**

`validation/ks1/KOR_SINAMA_MUHUR.json`, `.agent/ks3/` kopyasının baytı baytına kopyasıdır; SHA-256 `c9fd3dbb3aeeabda21041febd8683bfce999462e67c94fce5659f752b2983fd7` (KS.1'de önceden yazılan özetle aynı). `predictions_ks1.json` özeti KS.2 satırındaki değerle aynı (`b96642371a40b1b38a9a86ece493b33f5502a996b3bb29beb2ec4fc37e9b15fc`). İkisi de `validation/ks1/test_compare_ks1.py` ile denetlenir. Öngörüler, aralıklar, model ve ölçütler değiştirilmedi. Hesap: `validation/ks1/compare_ks1.py` → `validation/ks1/comparison_ks1.json`; karşılaştırma öngörü **merkeziyle** yapıldı.

| Ölçüt | Sonuç | Değer |
|---|---|---|
| K1 (ortanca \|sapma\| ≤ %15 ve ≥ 9 nokta ≤ %25) | **FAIL** | ortanca %20,8 (sınır %15); 11 noktanın 11'i %25 içinde |
| K2 (Spearman P1–P8 ≥ 0,7) | **PASS** | 0,952 |
| K3 (L1 sapması ≤ %15) | **PASS** (ölçüme karşı değil, aşağıdaki TM.12 notu) | öngörü 0,782, makaledeki değer 0,73 (kökeni belirsiz), sapma %7,1 |
| K4 (%68 aralığı 5–10 nokta kapsar) | **FAIL** | 11 noktanın 11'i (üst sınır 10) |
| Genel | **FAIL** | K1 ve K4 FAIL |

Noktalar (öngörü merkezi / ölçüm, ps; sapma): P1 60,5/75 (−%19,4); P2 58,4/74 (−%21,1); P3 68,1/86 (−%20,8); P4 52,9/70 (−%24,4); P5 60,5/76 (−%20,4); P6 53,8/69 (−%22,1); P7 47,9/63 (−%24,0); P8 48,1/58 (−%17,1); P9 60,7/69 (−%12,0); P10 46,2/60 (−%23,0); P11 96,6/98 (−%1,5).
Işık aktarımı (öngörü/makaledeki değer): L1 0,782/0,73 (+%7,1); L2 0,727/0,66 (+%10,1); L3 0,574/0,46 (+%24,7).

**TM.12 düzeltmesi:** bu üç değer ölçüm değildir ya da ölçüm olduğu bilinmiyor: 0,66 yazarların Geant4 sonucu, 0,73 ve 0,46'nın kökeni belirsiz (ikinci elden bilgi; asıl metin okunamadı). K3 PASS'i ön kayıttaki tanımıyla kayıtta kalır, ama **ışık toplamanın ölçümle doğrulandığı anlamına gelmez**. Genel sonuç zaten FAIL, değişmez.

- Bağımsız ön hesapla karşılaştırma: ortanca %20,8, 11/11 ≤ %25, Spearman 0,95, L1 0,782/0,73, %68 kapsama 11/11 ve K1–K4 sonuçları **aynı**; fark yok.
- 11 noktanın hepsinde CTR öngörüsü ölçümün **altında** (−%1,5 ile −%24,4): sapma sistematik, tek yönlü. K1 başarısızdır.
- K4: %68 aralıkları 11/11 noktayı kapsıyor; aralıklar ölçütün öngördüğünden geniş. Başarısızlıktır.
- K2 ve K3 PASS; bunlar K1 ve K4'ü değiştirmez. Genel sonuç FAIL.
- Hafıza sızıntısı notu (KS.1) geçerli: öngörüler ölçüme bakılmadan kilitlendi, ancak körlük kesin kanıtlanamaz.
- Model, girdi, aralık ve ölçüt bu sonuca göre **ayarlanmadı**.

## TM.10 — düzeltme notu: KS.1 tohum çakışması ve elektronik gürültü (POST-HOC, 2026-12-24)

- İnceleme, `ks1_ctr.rs` içinde çekiliş (d) ve dilim (k) tohumlarının XOR ile çakıştığını buldu (d == k iken aynı rastgele akış). Kilitli `predictions_ks1.json` ve `comparison_ks1.json` **değişmedi**; K1-K4 sonucu **FAIL** kalır.
- Düzeltilmiş tohumla ayrı POST-HOC koşu (`ks1_ctr --posthoc`, 11 nokta): merkez -%2,4 ile +%0,7 kayar (P1-P10 hep aşağı, P11 +%0,7); %68 kenarları en çok 5,0 ps (P11 üst kenarı), diğerlerinde ≤ 0,8 ps oynar; yalnız P1 en iyi eşiği 4,0 → 6,0 spe olur. Post-hoc: medyan |sapma| %22,0 (kilitli %20,8), ±%25 içinde 10/11, %68 kapsama 11/11. Sonuç değişmez. Ayrıntı: `validation/tm10/TM10.md`, `seed_effect.json`.
- Elektronik gürültü (S-TM9-1): Gundacker ve ark. 2023, Phys. Med. Biol. 68 165016 (4 mV rms / 130 mV tek SPAD = 0,0308), modelin kendi genliğine (3,084 mV) oranlanarak 0,095 mV. KS.1 merkezinde etki ≤ +0,12 ps (≤ %0,3), POST-HOC. Makalenin Bölüm 2.4.3'ü etkiyi ihmal edilebilir sayar, 3.6'dan 31 ps çıkar: çelişki belirsizlik olarak taşınır. Model zinciri 3 GHz, makale yüksek frekanslı okuma, ikinci kaynak 2 GHz: bant farkı yok sayıldı. Değer KS.1'e uydurulmadı.

## KS.4 — ikinci kör sınama, adım 1: öngörü kilidi (2026-12-25, MÜHÜR AÇILMADI)

Kaynak: DOI 10.1109/trpms.2024.3518479 (Broadcom NUV-MT, 48 V). Ölçülen değerler verilmedi ve aranmadı; karşılaştırma **YAPILMADI**, K1–K3 **MÜHÜR AÇILMADI**.

- Model: TM.11 `new` koşulu, commit `d886ca756997858115f28b992958b59e75ac9b9d`. `merge` adımı üç kaynak ağacının (df-engine-lod0, df-optics, df-core) bu commit ile aynı ve değişmemiş olduğunu denetler.
- SHA-256 (validation/ks4/predictions_ks4.json): `d15798c6e97942bbd58902dbbd37cf14222f6c6b9c7b85016f4114bdac30e4ad`
- SHA-256 (validation/ks4/criteria_ks4.json): `ef01c0213879180481f01f6267320e7a51f210aa3d4ad2045b4541c38a104156`
- SHA-256 (mühürlü cevap, görevde verilen): `a6a2a47980ba8aa7cf8fd233c196896eef2c05c0a45b178baa752cb7177904e0`

| Nokta | Düzenek (LGSO:Ce) | Merkez CTR FWHM [ps] | %68 aralık | %95 aralık | %68 yarı genişlik / merkez |
|---|---|---|---|---|---|
| S1 | 2 mm SiPM, 2x2x3 mm | 51,0 | 49,4–72,0 | 40,3–86,2 | 0,221 |
| S2 | 4 mm SiPM, 2x2x3 mm | 53,6 | 50,7–73,6 | 42,2–86,6 | 0,214 |
| S3 | 4 mm SiPM, 3x3x20 mm | 98,2 | 87,9–122,6 | 76,2–143,8 | 0,177 |

- Öngörülen sıralama (hızlıdan yavaşa): S1, S2, S3.
- **K3'ün genişlik koşulu ölçümden bağımsız olarak şimdiden sağlanmıyor:** S1 (%22,1) ve S2 (%21,4) %20 sınırını aşıyor. Mühür açılınca K3, dolayısıyla genel sonuç FAIL olur. Aralıklar koşudan önce sabitlenmişti, daraltılmadı.
- Merkez nominal girdilerle tek koşudur, çekilişlerin ortancası değildir (ortancalar 59,7 / 61,1 / 104,7 ps). Merkez %68 aralığının alt ucuna yakındır; olası neden, gürültü, algılayıcı yükselmesi, çapraz konuşma ve olay başına ışık verimi dağılımı aralıklarının nominalin üstüne doğru asimetrik olmasıdır (tek tek katkılar **ÖLÇÜLMEDİ**).
- S1'in en iyi eşiği (0,5 spe) taramanın alt sınırıdır; daha düşük eşik **ÖLÇÜLMEDİ**.
- Bilinen yanlılık: aynı model KS.1'de 2x2x3 noktalarını %12–24 düşük verdi. Merkeze düzeltme uygulanmadı.
- 48 V'taki PDE, tek hücre genliği (gürültü/SPE oranı), 15,5 V aşırı gerilimdeki çapraz konuşma ve LGSO'ya özgü optik sabitler **ÖLÇÜLMEDİ**; varsayılan aralıklar `criteria_ks4.json` içindedir.
- İkincil BGO noktaları (B1, B2, B3): **ÖNGÖRÜLMEDİ**; model Cherenkov fotonu üretmiyor.
- Hafıza notu: makalenin tablo değerleri hatırlanmıyor; benzer düzenekler için genel CTR mertebesi biliniyor olabilir, girdilerde kullanılmadı. Körlük kesin kanıtlanamaz.

**DZ.KS.4 ek notu (2026-12-25, POST-HOC; öngörü, ölçüt, optik özet ve model değişmedi, yeniden koşulmadı; mühür hâlâ kapalı):**

- SHA-256 (validation/ks4/optics_summary_ks4.json): `8d1940c140b7714ee8e9f59ba68656bcc679a543e208c5ed9fff580050fd7cb6`. Üç kilitli dosya `validation/ks4/test_lock_ks4.py` ile denetlenir.
- **Her girdi `criteria_ks4.json` içinde değil.** Gama enerjisi, algılayıcı düşme süresi (2 ns), 50 Ω, bant genişliği (3 GHz), CFD oranı ve zaman adımı TM.4 kilidinden; eşik listesi, kristal kırılma indisi, soğurma boyu, zaman kutusu ve adım sınırı TM.8 kilidinden gelir. İki dosya model commit'i `d886ca7`'den beri değişmedi. `ks4_ctr` artık bu değerleri sabit listeyle karşılaştırır, ara dosyalara yazar; farklı ya da kayıtsız ara dosyayı reddeder.
- **Sınırlılık:** bant genişliği modelde 3 GHz, düzenekte okuma 2 GHz (osiloskop 3,5 GHz). Değer TM.11'den değişmeden alındı ve taranmadı; CTR etkisi **ÖLÇÜLMEDİ**.
- **Sınırlılık:** merkezdeki gürültü/SPE oranı (0,0308) görev girdisi değildir; TM.10 oranıdır (4 mV / 130 mV, başka aygıt). Verilen 1,6 mV rms ile ancak tek hücre genliği 52 mV olsaydı aynı olurdu; bu genlik **ÖLÇÜLMEDİ**.
- **Sınırlılık:** merkez optiği (sigma 0,20) çekiliş ızgarasının (0,10 / 0,15 / 0,20) üst ucundadır; 2x2x3'te ışık toplaması yedi durumun ikinci yükseğidir (en yüksek: R 0,944, sigma 0,20). Bu, merkezin ortancanın altında kalmasını yalnız kısmen açıklar: sadece sigma 0,20 çekilişlerinde de ortanca merkezin S1'de %17,0, S2'de %10,2 üstündedir (tüm çekilişlerde %17,1 ve %14,0).
- Kayıtlı 512'şer çekilişe ln(CTR) doğrusal uyumu (yeni benzetim yok; betimleyici, nedensel sınama değil), merkeze göre ortalama kayma, S1 / S2: çapraz konuşma +%5,3 / +%5,4; gürültü +%3,4 / +%2,9; yüzey pürüzlülüğü +%2,7 / +%3,1; ışık verimi ve PDE +%2,1 / +%0,6; algılayıcı yükselmesi +%1,2 / +%0,8. Çekilişler `target/` altındadır, depoda değildir.

## KS.5 — KS.4 mührü açıldı (ikinci kör sınama, adım 2, 2026-12-25): **FAIL**

`validation/ks4/KOR_SINAMA_2_MUHUR.json`, `.agent/ks4/` kopyasının baytı baytına kopyasıdır; SHA-256 `a6a2a47980ba8aa7cf8fd233c196896eef2c05c0a45b178baa752cb7177904e0`, KS.4'te önceden yazılan özetle aynı. `predictions_ks4.json` ve `criteria_ks4.json` özetleri de KS.4 satırlarındakilerle aynı. Üçü `validation/ks4/test_compare_ks4.py` ile denetlenir. Öngörüler, aralıklar, model ve ölçütler değiştirilmedi; yeni benzetim koşulmadı. Hesap: `validation/ks4/compare_ks4.py` → `validation/ks4/comparison_ks4.json`; sapmalar öngörü **merkeziyle** hesaplandı. Ölçüm: DOI 10.1109/trpms.2024.3518479, Tablo II, 48 V (mühür dosyasından; makale bu oturumda açılmadı).

| Ölçüt | Sonuç | Değer |
|---|---|---|
| K1 (ortanca \|sapma\| ≤ %15 ve hiçbiri > %25 değil) | **FAIL** | ortanca %20,0; en büyük %30,1 (S1). İki koşul da sağlanmıyor |
| K2 (sıralama aynı) | **FAIL** | öngörülen S1, S2, S3; ölçülen S2, S1, S3 |
| K3 (%95 aralığı ≥ 2 nokta kapsar ve her %68 yarı genişlik ≤ merkezin %20'si) | **FAIL** | kapsama 3/3; yarı genişlik S1 0,221, S2 0,214, S3 0,177: genişlik koşulu S1 ve S2'de sağlanmıyor |
| Genel | **FAIL** | üç ölçütün üçü de FAIL |

| Nokta | Düzenek (LGSO:Ce) | Öngörü merkezi [ps] | Ölçüm [ps] | Sapma | %68 içinde | %95 içinde |
|---|---|---|---|---|---|---|
| S1 | 2 mm SiPM, 2x2x3 mm | 51,0 | 73 ± 1 | −%30,1 | hayır | evet |
| S2 | 4 mm SiPM, 2x2x3 mm | 53,6 | 67 ± 1 | −%20,0 | evet | evet |
| S3 | 4 mm SiPM, 3x3x20 mm | 98,2 | 102 ± 1 | −%3,8 | evet | evet |

- **TM.11 sonrası model 2x2x3 kristallerde bu sınamada da iyimser çıktı:** CTR'yi S1'de %30,1, S2'de %20,0 düşük öngördü. Aynı model KS.1'in 2x2x3 noktalarını %12–24 düşük vermişti; S1 sapması bu aralığın da dışındadır. TM.11 bu yanlılığı gidermedi. Üç noktanın üçünde de öngörü ölçümün altındadır.
- **Model aygıt etkisinin yönünü ters veriyor:** aynı 2x2x3 kristalde ölçüm 4 mm sensörü 6 ps daha iyi bulur (67'ye karşı 73 ps), model 2 mm sensörü 2,6 ps daha iyi öngördü. Nedeni bu görevde araştırılmadı: **ÖLÇÜLMEDİ**.
- %95 aralıklarının 3/3 kapsaması K3'ü geçirmez; aralıklar S1 ve S2'de ölçütün izin verdiğinden geniştir. S1 ölçümü %68 aralığının (49,4–72,0 ps) dışındadır.
- S3'ün %3,8 sapması tek 20 mm noktasıdır; K1–K3 sonucunu değiştirmez ve modelin uzun kristalde doğrulandığı anlamına gelmez.
- BGO noktaları (B1 2 mm 2x2x3, B2 4 mm 2x2x3, B3 4 mm 3x3x20): **ÖNGÖRÜLMEDİ**. Mühürdeki ölçümler (145 ± 1, 168 ± 1, 252 ± 2 ps) yalnız kayıt içindir; sapma hesaplanmadı, hiçbir ölçüte girmedi.
- Bağımsız ön hesapla karşılaştırma: sapmalar, ortanca, en büyük sapma, sıralamalar, kapsama, yarı genişlikler ve K1–K3 sonuçları **aynı**; fark yok.
- Körlük notu (KS.4) geçerli: öngörüler ölçüme bakılmadan kilitlendi, ancak körlük kesin kanıtlanamaz.
- Model, girdi, aralık ve ölçüt bu sonuca göre **ayarlanmadı**. Bu ölçümler artık açıktır; bundan sonra aynı noktalarla yapılacak her karşılaştırma POST-HOC'tur.

## TM.12 — yayımlanmış optik ve sonlu sensör (2026-12-25, **POST-HOC**, doğrulama değildir)

İki mühür de açıktı; KS.1 ve KS.4 sonuçları **FAIL** kalır. Ölçülen CTR'ye uydurulan çarpan ya da parametre yok. Ayrıntı ve kaynak durumu: `validation/tm12/TM12.md`.

| Sınama | Sonuç | Değer |
|---|---|---|
| Işık aktarımı 3/5/10/20 mm, yayımlanmış değere göre (sınır %8; zamanlamadan bağımsız) | **PASS** | −%4,8 / −%7,1 / −%5,6 / −%1,9 |
| Yayımlanmış CTR benzetimi, 6 durum (sınır %10) | **FAIL** | 5/6 içinde; 20 mm, LTE = 1: −%12,7 |

- Ortanca \|sapma\|, eski → yayımlanmış optik: KS.1 (11 nokta) %20,6 → %15,0; KS.4 (3 nokta) %20,0 → %14,7. 20 mm noktaları kötüleşti: P11 +%2,3 → +%6,8, S3 −%3,8 → +%5,1. 2x2x3 noktaları hâlâ %5-26 düşük: açık kapanmadı.
- KS.4'te gerçek etkin alan ve 200 µm pencere S1/S2 sırasını ölçülen yöne **döndürüyor**: S1 − S2 = −2,8 → +2,1 ps (ölçüm +6 ps). Yön doğru, büyüklük ölçülenin yaklaşık üçte biri. Pencere kırma indisi kaynaksızdır (1,52 varsayım; 1,41-1,57 aralığında +4,0 ile +1,4 ps). S1-S3 ve P11'in eşiği taramanın alt sınırında (0,5 spe): daha düşük eşik **ÖLÇÜLMEDİ**.
- TM.8'den beri merkez olan 0,20 rad pürüz **KAYNAKSIZDIR**: depodaki analitik tablonun (`library/optics/analytic_rough_teflon.csv`, commit `a8ebd26`) model varsayımından gelir.
- Yayımlanmış optik değerleri ikinci elden aktarıldı; asıl metinlerden doğrulama **ÖLÇÜLMEDİ**.

## TM.13 — kalan CTR açığının kökü (2026-12-25, **POST-HOC tanı**, doğrulama değildir)

**BULUNAMADI.** Model değişmedi, KS.1 ve KS.4 **FAIL** kalır. Ayrıntı: `validation/tm13/TM13.md`.

- Eşik taraması sahte tetik sınırıyla 0,05 spe'ye indi: P11, S1, S2 ve S3 en çok 0,2 ps değişti. TM.12'deki "daha düşük eşik ÖLÇÜLMEDİ" kaydı kapandı.
- Yayımlanmış optikte önceden yazılmış ölçütlerin hepsini geçen aday yok. Çürüyenler: az foton (üç biçimi), sabit eşik, büyük gürültü, ışık verimi yayılımı. Optiğe bağlı kalanlar: ortak saat kayması (38,6 ps, TANI; %10 sınırına karşı %11,7) ve çapraz konuşma (λ 0,31, TANI; P11/P10 oranı +%20,1).
- Parlatılmamış ama yansıtan karşı yüz 3 mm kristalde ışığı artırıyor: açığı kapatmıyor, büyütüyor.
- Ayırt edecek ölçümler (bölünmüş lazer darbesi, ışık zayıflatma, karanlık sayımdan çapraz konuşma, mutlak fotoelektron sayısı) TM13.md bölüm 4'te; hiçbiri yapılmadı: **ÖLÇÜLMEDİ**.

## KS.6 — üçüncü kör sınama, adım 1: öngörü kilidi (2026-12-27, MÜHÜR AÇILMADI)

Kaynak: DOI 10.1088/1361-6560/ace8ee (LYSO:Ce,Mg; FBK NUV-HD-CHK LF2 ve NUV-HD); kinetik DOI 10.1088/1361-6560/acbde4. Makaleler açılmadı, ölçülen değerler verilmedi ve aranmadı. Karşılaştırma **YAPILMADI**, K1–K4 **MÜHÜR AÇILMADI**.

- Model: TM.12 yayımlanmış optikli ana koşul (`published`), değişmeden; donmuş commit `a1075aa6900645bcca7c6c073843c813f6881136`, TM.12 commit'i `c1b7271af1452a2202d19c21737e745bb91ce991`. Kaynak ağacı özetleri (git): df-engine-lod0/src `7bf54ee9f22517b5bbaf54161da73eb6faac7274`, df-optics/src `4ddab17c3bd41fd6e302e119551cd3537b7394df`, df-core/src `4cf0e330413d311accbec9918f19124d5820d8a6`. `merge` bunları ve girdi dosyalarını denetler. TM.13 adayı ve KS.1/KS.4 düzeltme çarpanı yok.
- Donmuş kaynak, TM.12'nin kayıtlı 11 KS.1 noktasını (`ks6_ctr check`) birebir yeniden verdi.
- SHA-256 (validation/ks6/criteria_ks6.json): `78a72ee02df60b6f00f6f558273eb763e1b5b144291e3c4a82ced0d6f7ed6547` (ilk koşudan önce yazıldı)
- SHA-256 (validation/ks6/predictions_ks6.json): `fba8b276d050df870dda220f4668ca478a9514dacb503efbc80b2fcb80e73dcd`
- SHA-256 (validation/ks6/optics_summary_ks6.json): `dc7534ddc677d1a690bccc440e19b74c5763aeea390003361363ee285d7c5ed9`
- SHA-256 (mühürlü cevap, görevde verilen): `1b68166c574d24c19db39aca3667e858f6e25c936f3230616a0eaa0851480588`

| Nokta | SiPM, kristal | Merkez CTR FWHM [ps] | %68 aralık | %95 aralık | %68 yarı genişlik / merkez | yalnız ortak | yalnız özgü |
|---|---|---|---|---|---|---|---|
| A3 | LF2 maskesiz, 2x2x3 mm | 57,0 | 53,0–79,8 | 42,5–99,5 | 0,235 | 0,191 | 0,090 |
| B3 | LF2 M0, 2x2x3 mm | 53,8 | 51,1–75,3 | 41,6–91,5 | 0,225 | 0,210 | 0,082 |
| C3 | LF2 M1, 2x2x3 mm | 56,2 | 52,7–80,7 | 43,6–96,0 | 0,249 | 0,204 | 0,086 |
| D3 | LF2 M3, 2x2x3 mm | 63,0 | 58,6–91,6 | 47,3–111,6 | 0,262 | 0,208 | 0,090 |
| E3 | NUV-HD, 2x2x3 mm | 58,0 | 54,3–78,5 | 45,4–91,3 | 0,208 | 0,175 | 0,097 |
| A20 | LF2 maskesiz, 3x3x20 mm | 113,2 | 101,0–140,9 | 85,7–171,8 | 0,176 | 0,154 | 0,063 |
| B20 | LF2 M0, 3x3x20 mm | 110,0 | 98,7–139,9 | 81,3–169,8 | 0,187 | 0,162 | 0,072 |
| C20 | LF2 M1, 3x3x20 mm | 114,0 | 103,3–144,3 | 86,2–174,1 | 0,180 | 0,156 | 0,059 |
| D20 | LF2 M3, 3x3x20 mm | 124,8 | 114,4–159,5 | 94,3–195,4 | 0,181 | 0,168 | 0,068 |
| E20 | NUV-HD, 3x3x20 mm | 114,4 | 101,2–137,6 | 86,7–166,6 | 0,159 | 0,138 | 0,062 |

Son üç sütun %68 aralığın yarı genişliğinin merkeze oranıdır; ortak ve özgü bölümler ayrı 256'şar çekilişten gelir.

- 20 mm / 3 mm merkez oranı (K3 için): A 1,986; B 2,043; C 2,029; D 1,983; E 1,971. Öngörülen sıra (hızlıdan yavaşa): B3, C3, A3, E3, D3, B20, A20, C20, E20, D20.
- **K4'ün genişlik koşulu ölçümden bağımsız olarak şimdiden sağlanmıyor:** 3 mm noktalarının beşi de %20 sınırını aşıyor (%20,8–%26,2). Mühür açılınca K4, dolayısıyla genel sonuç **FAIL** olur. Aralıklar koşudan önce sabitlenmişti, daraltılmadı. B3, C3 ve D3'te yalnız ortak bölüm bile sınırı aşıyor (%21,0, %20,4, %20,8): SiPM'e ve noktaya özgü belirsizlikler sıfır olsaydı da koşul sağlanmazdı.
- **K2 zayıf bir sınamadır:** 3 mm ve 20 mm noktaları iki ayrı kümedir. Kümeler ölçümde de ayrıysa, küme içi sıra rastgele olsa bile beklenen Spearman 0,76, en kötü durumda 0,52'dir; 0,80'i geçmek SiPM sırasının doğrulandığı anlamına gelmez.
- Merkez nominal girdilerle tek koşudur ve çekiliş ortancasının altındadır (3 mm'de %11–14, 20 mm'de %3–8). Merkeze göre söylenirse ortanca 3 mm'de %12,1–16,4, 20 mm'de %3,4–8,4 yukarıdadır; merkez yine de on noktada %68 aralığın içindedir, alt sınırına yakındır. Neden, kilitten sonra ölçüldü (DZ.KS.6, `ks6_ctr limits`, [post_lock_limits_ks6.json](ks6/post_lock_limits_ks6.json)): merkezi nominalin tek yanına uzanan beş girdi çekiliş ortancasına alınınca merkez 3 mm'de %10,4–14,5, 20 mm'de %2,5–6,9 yükseliyor. Tek tek: kristal yükselmesi 3 mm'de +%3,3–4,5, 20 mm'de +%0,9–1,2; ışık verimi +%2,5–3,8; pencere 3 mm'de +%2,7–3,5, 20 mm'de −%1,2 ile +%0,9; PDE çarpanı (A–D) +%1,1–1,6; algılayıcı yükselmesi ±%0,5 içinde. Tek tek katkıların toplamı birlikte koşudan 3 mm'de küçüktür. Kalan 0,3–2,6 puanın kaynağı ayrıştırılmadı.
- C3, D3, B20, C20 ve D20'nin en iyi eşiği (0,5 spe, gürültünün yaklaşık 16 katı) taramanın alt sınırıdır. Kilitten sonra daha düşük eşikler ölçüldü (DZ.KS.6; TM.13'ün 0,05–0,4 spe eşikleri ve sahte tetik sınırı, aynı tohum, on merkez): C3, D3 ve B20'de en iyi eşik 0,5 spe'de kalıyor; C20 ve D20'de 0,4 spe'ye iniyor, CTR 0,1 ve 0,4 ps azalıyor (114,0 → 113,9; 124,8 → 124,4). Öteki beş nokta ve öngörülen sıra değişmiyor. 0,15 spe ve altı on noktanın hepsinde 0,5 spe'den kötü. Bu bir tanıdır: kilitli öngörü değişmedi, K1–K4 kilitli değerlerle okunacak. Çekilişlerde (aralıklarda) düşük eşiğin etkisi **ÖLÇÜLMEDİ**.
- VARSAYIM: Teflon sarım, parlatılmış yüzey, LYSO için en iyi eşik, LF2 mutlak PDE'si (0,60 x bağıl), pencere kırma indisi (1,41–1,57), %10 ışık verimi ve %10 PDE yayılımı. Pencere merkezde yok, çekilişte 0–200 µm. Verilen 0,3 mV/ps tek hücre eğimi modele girmedi, uyumu **ÖLÇÜLMEDİ**.
- Bilinen yanlılık: aynı model açık veride 2x2x3 noktalarını %5–26 düşük verdi. Merkeze uygulanmadı, yalnız aralık genişliğine girdi.
- İkincil, ölçüt dışı, **GİRDİ EKSİK** (10,5 V'taki PDE verilmemiş, yaklaşık 5 V değeri 0,54 kullanıldı): F3 59,9 ps, F20 117,3 ps; aralıkları **ÖLÇÜLMEDİ**.
- Hesap notu: merkezler donmuş `run_timing_sensor_scan` ile koştu. Çekilişlerin bir bölümü aynı işlevle, kalanı dalga biçimini son eşik geçişinde kesen `early_scan` ile hesaplandı. Sonradan 60 çekiliş donmuş işlevle, 360 çekiliş `early_scan` ile yeniden koşuldu; hepsi kayıtla bit düzeyinde aynı (`ks6_ctr audit`).
- Hafıza notu: makalenin konusu tanınıyor, bu düzenek ailesi için bulanık bir CTR mertebesi hatırlanıyor olabilir; emin olunan değer yok, hiçbir girdide kullanılmadı. KS.1'in P9–P11 noktaları (açık) bu düzeneğe yakındır. Körlük kesin kanıtlanamaz.

## KS.7 — KS.6 mührü açıldı (üçüncü kör sınama, adım 2, 2026-12-27): **FAIL**

`validation/ks6/KOR_SINAMA_3_MUHUR.json`, `.agent/ks6/` kopyasının baytı baytına kopyasıdır; SHA-256 `1b68166c574d24c19db39aca3667e858f6e25c936f3230616a0eaa0851480588`, KS.6'da önceden yazılan özetle aynı. `predictions_ks6.json` ve `criteria_ks6.json` özetleri de KS.6 satırlarındakilerle aynı. Üçü `validation/ks6/test_compare_ks6.py` ile denetlenir. Öngörüler, aralıklar, model ve ölçütler değiştirilmedi; yeni benzetim koşulmadı. Kilit sonrası tanı değerleri (`post_lock_limits_ks6.json`) karşılaştırmaya girmedi. Hesap: `validation/ks6/compare_ks6.py` → `validation/ks6/comparison_ks6.json`; sapmalar öngörü **merkeziyle** hesaplandı. Ölçüm: DOI 10.1088/1361-6560/ace8ee, Tablo 1, 511 keV, FWHM, istatistik hata 3 ps (mühür dosyasından; makale bu oturumda açılmadı).

| Ölçüt | Sonuç | Değer |
|---|---|---|
| K1 (ortanca \|sapma\| ≤ %15 ve hiçbiri > %25 değil) | **PASS** | ortanca %7,2; en büyük %15,9 (E3) |
| K2 (on noktada Spearman ≥ 0,80) | **PASS** (zayıf sınama) | 0,95; küme içi: 3 mm 0,56, 20 mm 1,00 |
| K3 (her SiPM'de 20 mm / 3 mm oranı ≤ %15 sapar) | **FAIL** | A +%22,5, B +%21,4, C +%20,3, D +%10,3, E +%20,4: beş SiPM'in dördü sınırın dışında |
| K4 (%95 aralığı ≥ 8 nokta kapsar ve her %68 yarı genişlik ≤ merkezin %20'si) | **FAIL** | kapsama 10/10; yarı genişlik A3 %23,5, B3 %22,5, C3 %24,9, D3 %26,2, E3 %20,8: genişlik koşulu 3 mm noktalarının hiçbirinde sağlanmıyor |
| Genel | **FAIL** | K3 ve K4 FAIL |

| Nokta | Öngörü merkezi [ps] | Ölçüm [ps] | Sapma | %68 içinde | %95 içinde |
|---|---|---|---|---|---|
| A3 | 57,0 | 66 | −%13,7 | evet | evet |
| B3 | 53,8 | 63 | −%14,5 | evet | evet |
| C3 | 56,2 | 64 | −%12,3 | evet | evet |
| D3 | 63,0 | 64 | −%1,6 | evet | evet |
| E3 | 58,0 | 69 | −%15,9 | evet | evet |
| A20 | 113,2 | 107 | +%5,8 | evet | evet |
| B20 | 110,0 | 106 | +%3,8 | evet | evet |
| C20 | 114,0 | 108 | +%5,5 | evet | evet |
| D20 | 124,8 | 115 | +%8,5 | evet | evet |
| E20 | 114,4 | 113 | +%1,3 | evet | evet |

20 mm / 3 mm oranı (öngörü / ölçüm): A 1,986/1,621; B 2,043/1,683; C 2,029/1,688; D 1,983/1,797; E 1,971/1,638.

- **Model kristal boyunun etkisini olduğundan büyük veriyor (K3):** 3 mm noktalarının beşi de ölçümün altında (iyimser), 20 mm noktalarının beşi de üstünde. İki ters yönlü sapma oranda toplanıyor. Nedeni bu görevde araştırılmadı: **ÖLÇÜLMEDİ**.
- **K2'nin PASS'i SiPM sırasının doğrulandığı anlamına gelmez.** 0,95 değeri büyük ölçüde 3 mm ve 20 mm kümelerinin ayrı olmasından gelir. Küme içi sıra (ölçüt değil):
  - 3 mm, Spearman 0,56: öngörülen B3, C3, A3, E3, D3; ölçülen B3, C3 = D3 (64 ps, eşit), A3, E3. Model D3'ü en yavaş öngördü, ölçümde C3 ile eşit.
  - 20 mm, Spearman 1,00: öngörülen ve ölçülen B20, A20, C20, E20, D20. Ölçümde B20, A20 ve C20 arasındaki farklar (1–2 ps) 3 ps istatistik hatadan küçüktür; bu üçünün sırası ölçümle ayırt edilmiş sayılmaz.
- %95 aralıklarının 10/10 kapsaması K4'ü geçirmez; aralıklar 3 mm'de ölçütün izin verdiğinden geniştir. Bu, mühür açılmadan önce KS.6'da yazılıydı.
- **Önceki iki sınamaya göre değişen:** K1 (ortanca ve en büyük sapma sınırı) ilk kez PASS; ortanca \|sapma\| KS.1'de %20,8, KS.4'te %20,0, burada %7,2. Uzun kristalde (20 mm) sapma %1–9; işareti değişti: önceki iki sınamanın tek 20 mm noktaları ölçümün altındaydı (P11 −%1,5, S3 −%3,8), burada beşi de üstünde. Küçük kristalde (2x2x3 mm) model hâlâ iyimser: %2–16 düşük (KS.1'de %12–24, KS.4'te %20–30).
- **Değişmeyen:** genel sonuç üç sınamada da FAIL; 2x2x3 mm noktalarının hepsi üç sınamada da ölçümün altında öngörüldü.
- Sınamalar arası fark yalnız modele bağlanamaz: model değişti (KS.4 TM.11, KS.6 TM.12 optiği), ama SiPM'ler, kristaller ve ölçütler de farklıdır. Paylar **ÖLÇÜLMEDİ**.
- İkincil, ölçüt dışı, **GİRDİ EKSİK**: F3 59,9 / 75 ps (−%20,2), F20 117,3 / 119 ps (−%1,4). Hiçbir ölçüte girmedi.
- Bağımsız ön hesapla karşılaştırma: tek fark K1 ortancasıdır, ön hesap %7,1, burada %7,152, yani %7,2 (A20 %5,770 ile D20 %8,535'in ortalaması; yuvarlama farkı). On sapma, en büyük sapma, Spearman, beş oran, kapsama ve K1–K4 sonuçları aynı.
- Körlük sınırları (KS.6) aynen geçerli. Hafıza notu: makalenin konusu tanınıyor, bu düzenek ailesi için bulanık bir CTR mertebesi hatırlanıyor olabilir; emin olunan değer yok, hiçbir girdide kullanılmadı. SiPM ailesi KS.1'den tanınıyor: KS.1'in P9–P11 noktaları (açık) bu düzeneğe yakındır. Körlük kesin kanıtlanamaz.
- Model, girdi, aralık ve ölçüt bu sonuca göre **ayarlanmadı**. Bu ölçümler artık açıktır; bundan sonra aynı noktalarla yapılacak her karşılaştırma POST-HOC'tur.

## KS.8 — üç kör sınamanın yeniden koşusu (2026-12-27): **TEKRARLANABİLİRLİK denetimi, yeni doğrulama değildir**

Merkezler sıfırdan (önce optik, sonra CTR) yeniden koşuldu; eski ara dosyalar kullanılmadı. Üç sınamanın sonucu **FAIL** kalır. Betik: `validation/ks8/rerun_ks8.py`; nokta nokta kayıtlı ve yeni merkez, fark, ölçüm ve sapma: [rerun_ks8.json](ks8/rerun_ks8.json).

| Sınama | Koşulan kilit commit'i | Kayıtla bit düzeyinde aynı merkez | En büyük fark | Model kaynağı kilitten sonra değişti mi | Aynı koşu `a26db6f` kaynağıyla | Sonuç |
|---|---|---|---|---|---|---|
| KS.1 | `31c1139` | 14/14 (11 CTR, 3 ışık aktarımı) | 0 | evet | 14/14 aynı | **FAIL** (K1, K4) |
| KS.4 | `0e7035d` | 3/3 | 0 | evet | 3/3 aynı | **FAIL** (K1, K2, K3) |
| KS.6 | `6c587d9` | 12/12 (10 nokta, ölçüt dışı F3 ve F20) | 0 | hayır | gerekmedi, kaynak aynı | **FAIL** (K3, K4) |

- KS.6 çekiliş örneklemi: 10 nokta x 3 küme x ilk 16 çekiliş = 480; hepsi kilitli koşunun `target/ks6` içindeki çekilişleriyle aynı. Bu çekilişler depoda yoktur, kilitli dosya yalnız yüzdelikleri tutar. Aralıkların tam yeniden hesabı üç sınamada da **ÖLÇÜLMEDİ**.
- Karşılaştırma betikleri kopya üzerinde yeniden çalıştırıldı; üçü de kayıtlı `comparison_ks*.json` içeriğini aynen verdi.
- Kilit programlarında yalnız çekiliş sayısı kısaltıldı (değişiklik JSON'da yazılıdır). `a26db6f` koşusu da kilit anındaki örnek programlarla yapıldı: bugünkü `ks1_ctr` düzeltilmiş tohum kullanır (TM.10) ve kilitli KS.1 merkezlerini vermez. KS.6'da kilitten sonra yalnız `ks6_ctr.rs` örnek programı değişti (DZ.KS.6 tanı adımı); koşu kilit anındaki sürümledir.
- Kilitli dosyalar, ölçütler ve aralıklar değişmedi. Birebir tekrar, hesabın belirlenimci olduğunu gösterir; modelin doğruluğu hakkında yeni bilgi vermez.
- Koşu tek makinede, rustc 1.100.1 ile yapıldı. Başka makine, işletim sistemi ya da derleyici: **ÖLÇÜLMEDİ**.

## TM.17 — Geant4 RealSurface 2.2 DAVIS LUT (2026-12-29, **POST-HOC tanı**, doğrulama değildir)

**Genel sonuç: `BULUNAMADI`.** Ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK TM.17" (`validation/tm17/criteria_tm17.json`). Resmi Geant4 v11.2.2 `RealSurface 2.2` DAVIS LUT veri seti (`PolishedTeflon` ve `RoughTeflon`, SHA-256 `9954dee0…76820`, `no_analytic_fallback = true`, serbest `sigma_alpha` yok) ile sınanan 4 adayın hiçbiri seçim (`S1–S4`) ve denetim (`A1–A3`) ölçütlerini birlikte geçmedi. Bu nedenle `oneri_tm17.json` yazılmadı, kütüphane kaynakları değişmedi ve `KS.1`, `KS.4`, `KS.6` **FAIL** olarak kalır. Ayrıntı: [TM17.md](tm17/TM17.md), [optics_summary_tm17.json](tm17/optics_summary_tm17.json), [results_tm17.json](tm17/results_tm17.json).

- **Bağımsız 3/5/10/20 mm LTE sınaması (`n_grease = 1,41`, sınır `≤%8`, `lost = 0`):** Her iki yüzey de **FAIL**. `PolishedTeflon`: `0,322 / 0,293 / 0,234 / 0,162` (`−%52,8` .. `−%57,9`, yüksek yüzey kaçışı `%58–%70`). `RoughTeflon`: `0,733 / 0,651 / 0,503 / 0,325` (`+%7,4 / +%5,5 / +%1,2 / −%15,9`; 3–10 mm sınır içinde, 20 mm sınır dışı).
- **4 adayın özet sonucu (`KS.1+KS.4` seçim / `KS.6` denetim):**
  1. `davis_polished_teflon_only` (`sourced: true`): seçim 3 mm `−%7,1` (maks `%20,05` `S1`), 20 mm `P11 +%25,8 / S3 +%20,5`, oranlar `+%45,7 / +%30,6`; KS.6 3 mm `−%6,8`, 20 mm `+%13,2`, `20/3` `%21,3` (`1/5`) → `S1,S2,S3` ve `A1–A3` kaldı.
  2. `davis_rough_teflon_only` (`sourced: true`): seçim 3 mm `−%22,1` (`TERS_YON`), 20 mm `+%76,7 / +%52,8`, oranlar `+%132,2 / +%93,9`; KS.6 3 mm `−%19,8`, 20 mm `+%47,1`, `20/3` `%80,1` (`0/5`) → `S1–S4` ve `A1–A3` kaldı.
  3. `davis_polished_plus_sourced_ct` (`sourced: true`): seçim 3 mm `−%6,6` (maks `%14,7`), 20 mm `+%27,9 / +%24,2`, oranlar `+%44,0 / +%23,9`; KS.6 3 mm `−%2,1`, 20 mm `+%17,6`, `20/3` `%19,1` (`1/5`) → `S2,S3` ve `A1,A2` kaldı.
  4. `davis_polished_plus_window_ct_diag` (`sourced: false / TANI`, `t = 0,20 mm` `VARSAYIM`): seçim 3 mm `−%1,8` (maks `%15,8`), 20 mm `+%32,6 / +%24,5`, oranlar `+%35,0 / +%22,9`; KS.6 3 mm `+%4,5`, 20 mm `+%23,3`, `20/3` `%18,2` (`2/5`) → `S2,S3` ve `A1,A2` kaldı.
- **`TM.15` `airgap(0,05)` kıyası ve pencere duyarlılığı:** `TM.15` Aday 11'de tüm ölçütleri geçen (`S1–S4`, `A1–A3`, KS.6 `20/3 = %0,9`) serbest `airgap(sigma_alpha = 0,05)` yüzeyi kaldırılıp Geant4 `PolishedTeflon` kullanıldığında 20 mm LCE `0,57–0,58`'den `0,22–0,28`'e düşmüş ve tüm 20 mm CTR noktaları `+%18,5 .. +%32,6` bozulmuştur. Pencere kalınlığı `0,10 / 0,20 / 0,40 mm` duyarlılığında da `S2, S3, A1, A2` hiçbir kalınlıkta geçmemiştir (`0,40 mm`'de `P1 +%20,5` ile `S1` de düşer).
- **Kümülâtif çoklu sınama:** 53 toplam aday (`TM.12–TM.17`), 31 ön kayıtlı aday (`TM.14–TM.17`); `KS.6` üçüncü kez kullanıldı. Olası model değişikliği yalnız görülmemiş 4. kör sınamada doğrulanabilir.

## KS.9 / KS.10 — dördüncü kör sınama (2026-12-29): **FAIL**

Kaynak: D. Mazzanti, S. Gomez, J. Mauricio et al., *"Below 100 ps CTR using FastIC+, an ASIC including on-chip digitization for ToF-PET and beyond"*, `arXiv:2506.11655v1` (13 Jun 2025), Table III (`511 keV`, `22Na`, Gaussian FWHM, `±1 ps`). Ön kayıt: `PRE_REGISTERED_CRITERIA_R3.md` → "EK KS.9" (`validation/ks9/criteria_ks9.json`). Model: `TM.18`/`TM.19` sonunda dondurulmuş çekirdek (`commit 1718ab04f5c254c6abc1189d4434e680abee4710`, `core_src_clean = true`, `free_tuned_parameters = false`, tohum `20261229`; `TM.12 ContactWrap` + `Merzi 2023` `200 µm` cam pencere `n = 1,52` + Meltmount `n = 1,582` + `Merzi 2023` Borel `P_CT` + `TM.19` Frank–Tamm LYSO Cherenkov + `FastIC+` `FWHM_PJ`/`FWHM_syst_gamma` çift sayım koruması). Bağımsız 3/5/10/20 mm LTE kontrolü (`optics_summary_ks9.json`): `−%1,81 .. −%6,84 ≤ %8` **PASS**.

- **Kilit SHA-256 bütünlüğü (`compare_ks9.py` / `test_compare_ks9.py`):** `KOR_SINAMA_4_MUHUR.json` = `712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798`, `predictions_ks9.json` (`predictions_ks9.sha256`) = `28923a6a6506f5932d4fd45eab3cc2f3f3fcea51d948f1fdfcf803f7b292e8c5`, `criteria_ks9.json` (`criteria_ks9.sha256`) = `7cc034009dc2731267dfe100386417e59c9ea08f1f065ffe96f27c9e6fea2398`. Öngörüler, aralıklar, ölçütler ve çekirdek model mühür açıldıktan sonra değiştirilmedi. Karşılaştırma: [comparison_ks9.json](ks9/comparison_ks9.json); ayrıntılı final rapor: [KS9_RAPOR.md](ks9/KS9_RAPOR.md).

| Ölçüt | Sonuç | Değer |
|---|---|---|
| K1 (8 ana noktada ortanca \|sapma\| ≤ %15 ve hiçbiri > %25 değil) | **FAIL** | ortanca `%13,96` (`≤ %15`), en büyük **`%28,31`** (`M8`); `%25`'i aşanlar: `M6` (`+%26,04`), `M8` (`+%28,31`) |
| K2 (8 ana noktada Spearman ≥ 0,80) | **PASS** *(zayıf sınama)* | `0,857`; küme içi (ölçüt dışı): `3 mm` `0,800`, **`20 mm` `0,000`** |
| K3 (`M6/M4`, `M7/M4`, `M4/M3` oran sapması ≤ %15) | **FAIL** | `M6/M4 +%7,64`, `M7/M4 +%2,68` (geçti); **`M4/M3 +%15,02`** (`> %15`, `%95` aralığının da dışında) kaldı |
| K4 (`%95` aralığı ≥ 6/8 kapsar ve maks `%68` yarı genişlik / merkez ≤ %20) | **PASS** *(sınırda)* | `%95` kapsama `6/8` (`M6, M8` dışarıda); maks `%68` yarı genişlik `%10,93` (`M2`); bilgi `%68` kapsaması `3/8` (`M1–M3`) |
| Genel | **FAIL** | K1 ve K3 FAIL |

| Nokta | Rol | Kristal, boyut, SiPM | Öngörü merkezi [ps] | Ölçüm [ps] | Sapma | `%68` aralık [ps] | `%68` / `%95` içinde |
|---|---|---|---:|---:|---:|---|---|
| M1 | Ana | Fast-LGSO `2×2×3`, FBK 3×3 (`50 µm`) | `82,46` | `85 ± 1` | `−%2,99` | `75,09–91,96` | evet / evet |
| M2 | Ana | LYSO CPI `2×2×3`, FBK 3×3 (`50 µm`) | `84,32` | `92 ± 1` | `−%8,35` | `76,60–95,04` | evet / evet |
| M3 | Ana | LYSO TAC `2×2×3`, FBK 3×3 (`50 µm`) | `92,65` | `91 ± 1` | `+%1,81` | `82,70–101,68` | evet / evet |
| M4 | Ana | LYSO TAC `2×2×3`, FBK 4×4 (`40 µm`) | `115,93` | `99 ± 1` | `+%17,10` | `104,73–128,07` | hayır / evet |
| M6 | Ana | LYSO TAC `2,8×2,8×20`, FBK 4×4 (`40 µm`) | `163,86` | `130 ± 1` | **`+%26,04`** | `147,85–182,22` | hayır / hayır |
| M7 | Ana | LYSO TAC `3×3×20`, FBK 4×4 (`40 µm`) | `164,73` | `137 ± 1` | `+%20,24` | `146,44–180,39` | hayır / evet |
| M8 | Ana | LYSO SG `3×3×20`, FBK 4×4 (`40 µm`) | `171,94` | `134 ± 1` | **`+%28,31`** | `155,79–190,92` | hayır / hayır |
| M9 | Ana | LYSO CPI `3,12×3,12×20`, FBK 4×4 (`40 µm`) | `149,61` | `135 ± 1` | `+%10,82` | `137,32–168,16` | hayır / evet |
| *M5* | *İkincil (`GİRDİ EKSİK`, ölçüt dışı)* | LYSO TAC `2×2×3`, HPK 3×3 (`50 µm`) | `99,29` | `110 ± 1` | `−%9,73` | `93,10–118,79` | evet / evet |

- **Ölçekleme oranları (öngörü / ölçüm):** `M6/M4` `1,4134 / 1,3131` (`+%7,64`), `M7/M4` `1,4209 / 1,3838` (`+%2,68`), `M4/M3` `1,2513 / 1,0879` (**`+%15,02`**, **FAIL**; `%95` `[1,093; 1,407]` dışında). `M6/M4` ve `M7/M4`'ün geçmesinde pay (`M6 +%26,04`, `M7 +%20,24`) ile paydanın (`M4 +%17,10`) ortak FBK 4×4 pozitif sapmasının birbirini götürmesi belirleyicidir.
- **K2 zayıf sınamadır:** `0,857` genel Spearman 3 mm ve 20 mm kümelerinin ayrıklığından gelir; 20 mm küme içi Spearman **`0,000`** (`öngörü M9, M6, M7, M8` vs `ölçüm M6, M8, M9, M7`).
- **Önceki üç kör sınama (`KS.1`, `KS.4`, `KS.6`) ile fark:**
  - Genel sonuç **4/4 sınamada `FAIL`** kalır (`KS.1`: K1,K4; `KS.4`: K1,K2,K3; `KS.6`: K3,K4; `KS.9`: K1,K3).
  - `K4` ilk kez **PASS** oldu (`%68` yarı genişlik `%10,1–%10,9 ≤ %20`, `KS.4`/`KS.6`'da `%20,8–%26,2` idi), ancak `%95` kapsaması `6/8` ile tam sınırda ve `%68` kapsaması `3/8`'dir (`FBK 4×4`'te `0/5`).
  - `KS.1` (`−%12 .. −%24`), `KS.4` (`−%20 .. −%30`) ve `KS.6` (`−%2 .. −%16`)'da tüm 3 mm noktaları ölçümün altındayken, burada `FBK 3×3` 3 mm noktaları ölçüme yaklaştı (`−%8,35 .. +%1,81`, `M3 +%1,81`), buna karşılık tüm `FBK 4×4` noktaları (`M4`, `M6–M9`) güçlü biçimde ölçümün **üstünde** (`+%10,82 .. +%28,31`) çıktı. `K1` ortanca sapması (`%13,96`) `KS.1`/`KS.4`'ten düşük, `KS.6`'dan (`%7,2`) yüksektir ve iki 20 mm noktası `%25`'i aştığı için `K1` yeniden **FAIL** olmuştur.
  - Farkların model (`TM.18`/`TM.19`), `FastIC+` elektroniği, SiPM ve kristal bileşenlerine ayrıştırılması **ÖLÇÜLMEDİ**.
- **Ölçüt dışı notlar ve statü:** Mühürdeki analog mod referansı `M3_analog = 87 ± 1 ps` (Şek. 12) ölçüte girmez. `M4` ve 20 mm'deki pozitif sapmanın `FWHM_PJ`/`FWHM_syst_gamma` aktarımı, `20 mm` optiği veya `τ_r`/`ILY` varsayımlarından hangisinden kaynaklandığı **sınanmadı (ÖLÇÜLMEDİ)**. Bu ölçümler artık açıktır; sonraki her analiz **`POST-HOC`** sayılır.


