# KS.9 / KS.10 — Dördüncü Kör Sınama Final Raporu: **FAIL**

**Genel sonuç: `FAIL`** (`K1`: **FAIL**, `K2`: **PASS** [zayıf sınama], `K3`: **FAIL**, `K4`: **PASS** [sınırda]).

Bu rapor, dördüncü kör sınamanın mührü açıldıktan sonra üretilen [`comparison_ks9.json`](comparison_ks9.json) çıktısını doğrudan okuyarak hazırlanmıştır. Öngörüler (`predictions_ks9.json`), kilit ölçütleri (`criteria_ks9.json`), mühür dosyası (`KOR_SINAMA_4_MUHUR.json`), karşılaştırma çıktısı (`comparison_ks9.json`), optik tablolar ve dondurulmuş çekirdek model kaynakları (`crates/df-optics/src`, `crates/df-engine-lod0/src`) mühür açıldıktan sonra **değiştirilmemiştir**. Hiçbir ölçüt gevşetilmemiş, hiçbir sayı yuvarlanarak yumuşatılmamıştır.

---

## 1. Mühür, Kilit Bütünlüğü ve Dondurulmuş Model

- **Deneysel kaynak (mühürlü tablo):** D. Mazzanti, S. Gomez, J. Mauricio et al., *"Below 100 ps CTR using FastIC+, an ASIC including on-chip digitization for ToF-PET and beyond"*, `arXiv:2506.11655v1 [physics.ins-det]` (13 Jun 2025), Table III (*Best CTR results performed with FastIC+ TDC, 511 keV, 22Na, Gaussian FWHM, `±1 ps`*).
- **Ön kayıt:** `validation/PRE_REGISTERED_CRITERIA_R3.md` → **EK KS.9** ve [`criteria_ks9.json`](criteria_ks9.json) (koşudan önce kilitlendi; `blind = true`).
- **Dondurulmuş çekirdek model:** `TM.18`/`TM.19` sonundaki kaynak ağacı, commit `1718ab04f5c254c6abc1189d4434e680abee4710` (`core_src_clean = true`, `free_tuned_parameters = false`, tohum `20261229`):
  - `crates/df-core/src`: `4cf0e330413d311accbec9918f19124d5820d8a6`
  - `crates/df-optics/src`: `72a06e88ea9e233e2ce4a546899cf2c62f1f87a7`
  - `crates/df-engine-lod0/src`: `c7446c6aaaae1c62061bc458d0bb273540b4e1ee`
- **Fizik zinciri (sıfır CTR-ayarlı serbest parametre):**
  - **Optik:** CTR'den bağımsız `TM.17` 3/5/10/20 mm LTE sınamasını geçen `TM.12 ContactWrap` (`R = 0,98`, `n = 1,37`, `σ_α = 0,5°`, `n_crystal = 1,82`, `L_abs = 300 mm`, `L_sc = 700 mm`, JINST 8 P07014; `optics_summary_ks9.json` içinde bağımsız LTE kontrolü `−%1,81 .. −%6,84 ≤ %8` **PASS**, `lost = 0`) + `Merzi 2023` (JINST 18 P05040) `200 µm` cam pencere (`SensorWindow::new`, `n = 1,52`) + Cargille Meltmount (`n = 1,582`).
  - **Zamanlama ve çapraz konuşma:** `df_engine_lod0::timing::run_timing_sensor_scan` (merkez `8 000` olay, `256` katmanlı belirsizlik çekilişi × `1 500` olay), `AvalancheNoise::from_prompt_crosstalk_prob` (`Merzi 2023` `10 V` OV doğrudan `P_CT`: `3×3` `0,235`, `4×4` `0,185`, `AP/DeCT = 0`), DOI (`mu = 0,81863 cm⁻¹` LYSO NIST XCOM / `0,78 cm⁻¹` Fast-LGSO) ve lider kenar düşük eşik taraması (`0,3–32 spe`).
  - **Cherenkov (`TM.19`):** `df_optics::cherenkov::CherenkovRadiator::lyso` (`390–750 nm` CSDA Frank–Tamm: `7,61` foton/olay, NUV-MT tayf ağırlıklı PDE ile `ArrivalMix` `prompt_frac`).
  - **FastIC+ zamanlama bütçesi (çift sayım koruması):** Şekil 10 `FWHM_PJ` (`85 ps` 3×3 / `145 ps` 4×4) `sptr_fwhm_ps` olarak verilir, `noise_rms_mv = 0,0` tutulur; sabit sistem tabanı `FWHM_syst_gamma = sqrt(max(0, FWHM_syst² − 28²))` iki dedektör için karesel (`√2 · FWHM_syst_gamma`: `46,15 ps` 3×3, `70,21 ps` 4×4) eklenir.
  - **Kilit anı iç tutarlılık denetimleri (`predictions_ks9.json`):** `checks.all_ok = true`, kütüphane zincir farkı `4,00e-15 ns`, `early_scan` göreli farkı `%1,49`, `early_scan_fallback_events = 0`.
- **SHA-256 kilit özetleri (`compare_ks9.py` ve `test_compare_ks9.py` ile sabitlenmiştir):**

| Kilitli dosya | SHA-256 | Kilit dosyası |
|---|---|---|
| `KOR_SINAMA_4_MUHUR.json` | `712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798` | `criteria_ks9.json` / `predictions_ks9.json` içinde sabitli |
| `predictions_ks9.json` | `28923a6a6506f5932d4fd45eab3cc2f3f3fcea51d948f1fdfcf803f7b292e8c5` | `predictions_ks9.sha256` (eşleşiyor) |
| `criteria_ks9.json` | `7cc034009dc2731267dfe100386417e59c9ea08f1f065ffe96f27c9e6fea2398` | `criteria_ks9.sha256` (eşleşiyor) |

---

## 2. K1–K4 Ölçüt Kırılımı (`comparison_ks9.json`)

Tüm ölçütler yalnızca 8 ana nokta (`M1–M4`, `M6–M9`) ve öngörü **merkezleri** üzerinden değerlendirilir. `M5` (`HPK S13360-3050VE`, `GİRDİ EKSİK`) ikincildir ve hiçbir ölçüte girmez.

| Ölçüt | Ön kayıtlı kilitli koşul | Ölçülen / hesaplanan değer | Sonuç |
|---|---|---|---|
| **K1** (doğruluk) | 8 ana noktada ortanca `\|merkez − ölçülen\| / ölçülen ≤ %15` **VE** en büyük `≤ %25` | Ortanca **`%13,96`** (`≤ %15`, geçti); en büyük **`%28,31`** (`M8`, `> %25`, kaldı). `%25`'i aşan noktalar: **`M6` (`+%26,04`)** ve **`M8` (`+%28,31`)** (`6/8` nokta `≤ %25`) | **FAIL** |
| **K2** (sıralama) | 8 ana nokta üzerinde Spearman `ρ ≥ 0,80` (küme içi ayrıca raporlanır, ölçüte girmez) | Genel Spearman **`0,857`** (`6/7 ≥ 0,80`). Küme içi (ölçüt dışı): `3 mm` (`M1–M4`) **`0,800`**, `20 mm` (`M6–M9`) **`0,000`** | **PASS** *(zayıf sınama)* |
| **K3** (ölçekleme oranları) | `M6/M4`, `M7/M4` ve `M4/M3` merkez oranlarının her biri ölçülen orandan `≤ %15` sapar | `M6/M4`: `+%7,64` (geçti); `M7/M4`: `+%2,68` (geçti); **`M4/M3`: `+%15,02`** (`0,15016 > 0,15`, kaldı; `%95` aralığının da dışında) | **FAIL** |
| **K4** (aralık kalibrasyonu) | `%95` aralığı `≥ 6/8` ana noktayı kapsar **VE** `%68` yarı genişlik / merkez hiçbir ana noktada `> %20` olmaz | `%95` kapsama **`6/8`** (`≥ 6`, tam alt sınırda; `M6` ve `M8` dışarıda); en büyük `%68` yarı genişlik / merkez **`%10,93`** (`M2`, aralık `%10,07–%10,93 ≤ %20`). Bilgi `%68` kapsaması: `3/8` (`M1–M3`) | **PASS** *(sınırda)* |
| **Genel** | `K1`, `K2`, `K3` ve `K4` birlikte `PASS` ise `PASS`, aksi hâlde `FAIL` | `K1` ve `K3` **FAIL** | **FAIL** |

### 2.1. K2 Küme İçi Sıralama Ayrıntısı (Ölçüt Dışı, Raporlanır)

- **Genel sıralama (hızlıdan yavaşa):**
  - Öngörülen: `M1 (82,46) < M2 (84,32) < M3 (92,65) < M4 (115,93) < M9 (149,61) < M6 (163,86) < M7 (164,73) < M8 (171,94)`
  - Ölçülen: `M1 (85) < M3 (91) < M2 (92) < M4 (99) < M6 (130) < M8 (134) < M9 (135) < M7 (137)`
- **`3 mm` kümesi (`M1–M4`, Spearman = `0,800`):** Yalnız `M2` (`92 ± 1 ps`) ile `M3` (`91 ± 1 ps`) yer değiştirmiştir; ölçülen fark `1 ps` olup ölçüm belirsizliği (`±1 ps`) mertebesindedir.
- **`20 mm` kümesi (`M6–M9`, Spearman = `0,000`):** Model `20 mm` içinde `M9` (CPI, `149,6 ps`) ile `M8` (Saint-Gobain, `171,9 ps`) arasında `22,3 ps` yayılım ve `M9 < M6 < M7 < M8` sırası öngörmüştür; ölçüm ise tüm 20 mm noktalarını `130–137 ps` (`7 ps`) dar bandında ve `M6 < M8 < M9 < M7` sırasında vermiştir. `K2 = 0,857` değerinin `0,80`'i geçmesi esasen `3 mm` (`85–99 ps`) ile `20 mm` (`130–137 ps`) kümelerinin ayrıklığından kaynaklanır; **20 mm içi sıralama doğrulanmamıştır**.

### 2.2. K3 Ölçekleme Oranları Ayrıntısı

| Oran | Tanım | Öngörü merkezi | Öngörü `%68` aralığı | Öngörü `%95` aralığı | Ölçülen oran | Sapma | `%68` / `%95` içinde (bilgi) | Sınır (`≤ %15`) |
|---|---|---:|---|---|---:|---:|---|---|
| `M6/M4` | 20 mm (`2,8×2,8`) / 3 mm (`2×2`), LYSO TAC + FBK 4×4 | `1,4134` | `1,232 – 1,634` | `1,083 – 1,855` | `1,3131` (`130/99`) | `+%7,64` | evet / evet | geçti |
| `M7/M4` | 20 mm (`3×3`) / 3 mm (`2×2`), LYSO TAC + FBK 4×4 | `1,4209` | `1,236 – 1,614` | `1,081 – 1,821` | `1,3838` (`137/99`) | `+%2,68` | evet / evet | geçti |
| **`M4/M3`** | **FBK 4×4 (`40 µm`) / FBK 3×3 (`50 µm`), LYSO TAC `2×2×3`** | **`1,2513`** | `1,184 – 1,346` | `1,093 – 1,407` | **`1,0879`** (`99/91`) | **`+%15,02`** | **hayır / hayır** | **KALDI (`FAIL`)** |

- **`M4/M3` başarısızlığı yumuşatılamaz:** Sapma `0,150162` (`+%15,02`) ile `%15,00` sınırını aşmaktadır ve ölçülen `1,0879` oranı modelin `%95` alt sınırının (`1,0930`) da altındadır. Model `3×3` → `4×4` geçişinde `+%25,1` CTR artışı öngörürken ölçüm yalnız `+%8,8` (`91 → 99 ps`) vermiştir.
- **`M6/M4` ve `M7/M4` geçişindeki yanlılık sadeleşmesi:** `M6/M4` (`+%7,64`) ve `M7/M4` (`+%2,68`) oranlarının `%15` içinde kalmasında, pay (`M6 +%26,04`, `M7 +%20,24`) ile paydanın (`M4 +%17,10`) her ikisinin de FBK 4×4 üzerinde pozitif sapma taşıyıp oranda büyük ölçüde birbirini götürmesi (`1,2604 / 1,1710 = 1,0764`; `1,2024 / 1,1710 = 1,0268`) belirleyicidir.

---

## 3. Tüm Noktalar Tablosu (8 Ana + 1 İkincil)

### 3.1. Öngörü vs Ölçüm (`comparison_ks9.json`)

| ID | Rol | Kristal ve boyut [mm³] | SiPM | Öngörü merkezi [ps] | Cherenkov kapalı [ps] *(bilgi)* | Ölçüm [ps] | Sapma | `%68` aralık [ps] | `%68` yarı gen. / merk. | `%68` içinde | `%95` aralık [ps] | `%95` içinde |
|---|---|---|---|---:|---:|---:|---:|---|---:|---|---|---|
| **M1** | Ana | Fast-LGSO:Ce (Oxide), `2×2×3` | FBK NUV-HD-MT LFv2 M0 3×3 (`50 µm`) | `82,46` | `81,45` | `85 ± 1` | `−%2,99` | `75,09 – 91,96` | `0,1023` | evet | `66,95 – 106,24` | evet |
| **M2** | Ana | LYSO:Ce,Ca (CPI), `2×2×3` | FBK NUV-HD-MT LFv2 M0 3×3 (`50 µm`) | `84,32` | `82,87` | `92 ± 1` | `−%8,35` | `76,60 – 95,04` | `0,1093` | evet | `69,86 – 105,52` | evet |
| **M3** | Ana | LYSO:Ce,Ca (TAC), `2×2×3` | FBK NUV-HD-MT LFv2 M0 3×3 (`50 µm`) | `92,65` | `91,61` | `91 ± 1` | `+%1,81` | `82,70 – 101,68` | `0,1024` | evet | `75,49 – 113,92` | evet |
| **M4** | Ana | LYSO:Ce,Ca (TAC), `2×2×3` | FBK NUV-HD-MT LF M0 4×4 (`40 µm`) | `115,93` | `116,62` | `99 ± 1` | `+%17,10` | `104,73 – 128,07` | `0,1007` | **hayır** | `96,53 – 142,94` | evet |
| **M6** | Ana | LYSO:Ce,Ca (TAC), `2,8×2,8×20` | FBK NUV-HD-MT LF M0 4×4 (`40 µm`) | `163,86` | `160,63` | `130 ± 1` | **`+%26,04`** | `147,85 – 182,22` | `0,1049` | **hayır** | `132,90 – 197,34` | **hayır** |
| **M7** | Ana | LYSO:Ce,Ca (TAC), `3×3×20` | FBK NUV-HD-MT LF M0 4×4 (`40 µm`) | `164,73` | `161,04` | `137 ± 1` | `+%20,24` | `146,44 – 180,39` | `0,1030` | **hayır** | `132,55 – 195,44` | evet |
| **M8** | Ana | LYSO:Ce (Saint-Gobain), `3×3×20` | FBK NUV-HD-MT LF M0 4×4 (`40 µm`) | `171,94` | `167,76` | `134 ± 1` | **`+%28,31`** | `155,79 – 190,92` | `0,1021` | **hayır** | `138,79 – 206,08` | **hayır** |
| **M9** | Ana | LYSO:Ce,Ca (CPI), `3,12×3,12×20` | FBK NUV-HD-MT LF M0 4×4 (`40 µm`) | `149,61` | `146,70` | `135 ± 1` | `+%10,82` | `137,32 – 168,16` | `0,1031` | **hayır** | `124,42 – 185,65` | evet |
| *M5* | *İkincil (`GİRDİ EKSİK`, ölçüt dışı)* | LYSO:Ce,Ca (TAC), `2×2×3` | HPK S13360-3050VE 3×3 (`50 µm`) | `99,29` | `99,26` | `110 ± 1` | `−%9,73` | `93,10 – 118,79` | `0,1294` | evet | `81,78 – 135,66` | evet |

- **İkincil nokta `M5` notu:** Makalenin Şekil 10'unda `HPK S13360-3050VE` için `FastIC+` `FWHM_PJ` ve `FWHM_syst` verilmediğinden `KS.9` ön kaydında `GİRDİ EKSİK` ve ikincil olarak işaretlenmiş, `KS.1` `P1` SPTR (`135 ps`) ve `3×3` taban (`43 ps`) `VARSAYIM` vekilleriyle bilgi amaçlı hesaplanmıştır. `K1–K4`'e girmez.
- **Analog mod referansı (ölçüt dışı, karşılaştırılmadı):** `KOR_SINAMA_4_MUHUR.json` ayrıca Şekil 12 analog mod kıyası olarak `M3_analog = 87 ± 1 ps` kaydını içerir (dijital TDC modu `M3 = 91 ± 1 ps`); hiçbir ölçüte girmez.

### 3.2. Kilitli Öngörü İç Bileşenleri (`predictions_ks9.json`, Bilgi)

| ID | Ort. LCE | Ort. sint. pe | Ort. Cherenkov pe | En iyi eşik [spe] | Yalnız benzetim CTR [ps] | `√2·FWHM_syst_gamma` [ps] | Birleşik merkez [ps] | Çekiliş ortancası [ps] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| M1 | `0,723` | `7 987` | `2,43` | `2,0` | `68,34` | `46,15` | `82,46` | `84,00` |
| M2 | `0,723` | `9 981` | `2,43` | `3,0` | `70,57` | `46,15` | `84,32` | `85,35` |
| M3 | `0,723` | `6 656` | `2,43` | `1,5` | `80,34` | `46,15` | `92,65` | `91,53` |
| M4 | `0,744` | `6 579` | `2,40` | `6,0` | `92,25` | `70,21` | `115,93` | `115,48` |
| M6 | `0,457` | `3 887` | `1,42` | `2,0` | `148,05` | `70,21` | `163,86` | `164,48` |
| M7 | `0,462` | `3 937` | `1,44` | `3,0` | `149,01` | `70,21` | `164,73` | `164,81` |
| M8 | `0,462` | `4 352` | `1,44` | `3,0` | `156,95` | `70,21` | `171,94` | `172,96` |
| M9 | `0,464` | `5 940` | `1,45` | `3,0` | `132,11` | `70,21` | `149,61` | `151,00` |
| *M5* | `0,723` | `5 718` | `2,09` | `3,0` | `87,91` | `46,15` | `99,29` | `104,12` |

---

## 4. Önceki Kör Sınamalarla (`KS.1`, `KS.4`, `KS.6`) Karşılaştırma

| Özellik / Ölçüt | 1. Kör Sınama (`KS.1` / `KS.3`) | 2. Kör Sınama (`KS.4` / `KS.5`) | 3. Kör Sınama (`KS.6` / `KS.7`) | 4. Kör Sınama (`KS.9` / `KS.10`) |
|---|---|---|---|---|
| **Kaynak düzenek** | Gundacker 2020 (PMB 65, HF okuma, 11 LYSO/LSO) | TRPMS 2024 (Broadcom NUV-MT 48 V, 3 LGSO; 3 BGO öngörülmedi) | PMB 2023 (FBK NUV-HD-CHK/NUV-HD, 10 LYSO:Ce,Mg + 2 ikincil) | Mazzanti vd. 2025 (arXiv:2506.11655v1, `FastIC+` ASIC+TDC, 8 ana + 1 ikincil) |
| **Model** | `TM.8` (hava aralığı, DOI, LED, `P_CT=0`, Cherenkov yok) | `TM.11` (`TM.8` + çapraz konuşma/gürültü katmanlı aralıklar) | `TM.12` yayımlanmış `ContactWrap` (merkezde pencere yok, `P_CT`/Cherenkov yok) | `TM.18`/`TM.19` donmuş çekirdek (`TM.12 ContactWrap` + `200 µm` pencere + Borel `P_CT` + Frank–Tamm LYSO Cherenkov + `FastIC+` taban) |
| **Ana nokta** | `11` (`10× 3 mm`, `1× 20 mm`) | `3` (`2× 3 mm`, `1× 20 mm`) | `10` (`5× 3 mm`, `5× 20 mm`) | `8` (`4× 3 mm`, `4× 20 mm`) |
| **Genel sonuç** | **FAIL** | **FAIL** | **FAIL** | **FAIL** |
| **K1** | **FAIL** — ortanca `%20,8`, `11/11 ≤ %25` (maks `−%24,4`) | **FAIL** — ortanca `%20,0`, maks `−%30,1` (`S1`) | **PASS** — ortanca `%7,2`, maks `−%15,9` (`E3`) | **FAIL** — ortanca `%13,96` (`≤ %15`), maks **`+%28,31`** (`M8`); `M6` ve `M8` `> %25` |
| **K2** | **PASS** — `P1–P8` Spearman `0,952` (`≥ 0,70`) | **FAIL** — `S1,S2,S3` ≠ `S2,S1,S3` | **PASS** *(zayıf)* — `0,948` (3 mm `0,564`, 20 mm `1,000`) | **PASS** *(zayıf)* — `0,857` (3 mm `0,800`, **20 mm `0,000`**) |
| **K3** | **PASS*** — `L1 +%7,1` *(TM.12 notu: ölçüm kökeni belirsiz)* | **FAIL** — `%95 3/3`, `%68` yarı gen. `S1 %22,1`, `S2 %21,4 > %20` | **FAIL** — `20/3 mm` oranı `4/5` SiPM'de `> %15` (`+%10,3 .. +%22,5`) | **FAIL** — `M6/M4 +%7,64`, `M7/M4 +%2,68` geçti; **`M4/M3 +%15,02`** (`> %15`) kaldı |
| **K4** | **FAIL** — `%68` kapsaması `11/11` (sınır `[5, 10]`, aşırı geniş) | *(KS.4'te aralık ölçütü K3'tü)* | **FAIL** — `%95 10/10`, `5/5` 3 mm `%68` yarı gen. `%20,8–%26,2 > %20` | **PASS** *(sınırda)* — `%95 6/8` (`≥ 6`), maks `%68` yarı gen. `%10,93 ≤ %20` (bilgi `%68`: `3/8`) |
| **3 mm sapma** | `10/10` negatif (`−%12,0 .. −%24,4`) | `2/2` negatif (`−%20,0 .. −%30,1`) | `5/5` negatif (`−%1,6 .. −%15,9`) | Karma: FBK 3×3 `−%8,35 .. +%1,81` (`M1,M2` negatif, `M3` `+%1,81`); FBK 4×4 `M4 +%17,10` |
| **20 mm sapma** | `1/1` negatif (`−%1,5`) | `1/1` negatif (`−%3,8`) | `5/5` pozitif (`+%1,3 .. +%8,5`) | `4/4` pozitif (`+%10,82 .. +%28,31`) |

### Önceki Sınamalara Göre Ne Değişti, Ne Değişmedi?

1. **Değişmeyen ana gerçek:** Dört bağımsız kör sınamanın **dördü de (`4/4`) `FAIL`** vermiştir. Model genel bir CTR öngörü aracı olarak doğrulanmamıştır.
2. **Aralık kalibrasyonu (`K4`) ilk kez geçti — ama sınırda:** `KS.1` aşırı geniş (`11/11` `%68`), `KS.4` ve `KS.6` ise tek taraflı asimetrik belirsizlikler yüzünden mühür açılmadan `%20` yarı-genişlik sınırını aşmıştı (`%20,8–%26,2`). `KS.9`'da dengeli aralıklarla yarı genişlik `%10,1–%10,9` oldu ve çekiliş ortancası merkeze çok yaklaştı; `%95` aralığı `6/8` noktayı kapsayarak `K4`'ü geçirdi. Yine de `6/8` tam alt sınırdır ve `%68` kapsaması yalnız `3/8`'dir (FBK 4×4'te `0/5`).
3. **3 mm kristallerdeki evrensel iyimser (negatif) yanlılık ilk kez kırıldı, ancak FBK 4×4'te güçlü pozitif (kötümser) yanlılık belirdi:** Önceki üç sınamada 17 kısa (`2×2×3`) noktanın tamamı ölçümün altında kalmıştı (`−%1,6 .. −%30,1`). `KS.9`'da FBK 3×3 üzerindeki üç 3 mm nokta (`M1–M3`) ölçüme `−%8,35 .. +%1,81` bandında yaklaştı ve `3/3` `%68` aralığında kaldı. Buna karşılık FBK 4×4 üzerindeki beş noktanın tamamı (`M4`, `M6–M9`) `+%10,82 .. +%28,31` ile ölçümün **üstünde** çıktı.
4. **20 mm pozitif sapması büyüdü ve küme içi sıralama bozuldu:** `TM.12 ContactWrap` optiğine geçildiğinden beri (`KS.6` ve `KS.9`) tüm 20 mm noktaları pozitif sapmaktadır; `KS.6`'da `+%1,3 .. +%8,5` olan bu sapma `KS.9`'da `+%10,82 .. +%28,31`'e yükseldi, `M6` ve `M8` `%25` sınırını aştı (`K1 FAIL`) ve `20 mm` içi Spearman `KS.6`'daki `1,000`'dan `0,000`'a düştü.
5. **Etken ayrıştırması:** Sınamalar arası fark yalnız `TM.18`/`TM.19` çekirdek eklemelerine (cam pencere, Borel `P_CT`, Frank–Tamm Cherenkov) bağlanamaz; okuma elektroniği (HF amplifikatör+osiloskop yerine entegre `FastIC+` ASIC+TDC), SiPM nesli (`NUV-HD-MT`), kristaller ve ölçütler de farklıdır. Ayrı paylar **ÖLÇÜLMEDİ**.

---

## 5. Kilit Sonrası Gözlemler ve Sınırlılıklar (**POST-HOC, sınanmamıştır — doğrulama değildir**)

Aşağıdaki gözlemler yalnızca `comparison_ks9.json` ve `predictions_ks9.json` sayılarının betimleyici okumasıdır; hiçbiri yeni benzetimle sınanmamıştır (**ÖLÇÜLMEDİ**) ve modelde hiçbir değişiklik yapılmamıştır:

1. **FBK 3×3 vs FBK 4×4 ayrışması ve `M4/M3` (`K3 FAIL`):** `M1–M3` (`FBK 3×3`) sapmaları `−%8,35 .. +%1,81` iken, aynı kristalde (`LYSO TAC 2×2×3`) yalnız SiPM'in `FBK 4×4`'e geçtiği `M4` noktasında sapma `+%17,10`'a sıçramaktadır (`115,93` vs `99 ± 1 ps`). `M4`'te yalnız benzetim CTR'si `92,25 ps`, karesel eklenen `√2·FWHM_syst_gamma` ise `70,21 ps`'dir (`hypot(92,25; 70,21) = 115,93 ps`). Şekil 10'daki tek-foton `16 V` OV lazer değerlerinin (`FWHM_PJ = 145 ps`, `FWHM_syst = 57 ps`) çok-fotonlu `511 keV` `10 V` OV gama rejimine bu biçimde aktarılmasının `4×4` için fazla kötümser kalıp kalmadığı veya kısmi çift sayım / kapasitans-bant farkı içerip içermediği **ÖLÇÜLMEDİ**.
2. **20 mm kristallerdeki `+%10,8 .. +%28,3` sapma ve `0,000` küme içi Spearman:** `M6–M9` noktalarının dördü de `FBK 4×4` üzerindedir; dolayısıyla `4×4` elektronikleri ile `20 mm` optik/DOI modelinin (`mean_lce = 0,457–0,464`) ayrı katkıları bu veride iç içedir. Ayrıca model `M8` (Saint-Gobain, `τ_r = 68 ps`) ile `M9` (CPI, `ILY = 45 k`, `τ_r = 25 ps` `VARSAYIM`) arasında `22,3 ps` fark öngörürken ölçüm neredeyse eşittir (`134` vs `135 ps`). Girdi `τ_r`/`ILY` varsayımlarının ve `TM.12` 20 mm optiğinin payı **ÖLÇÜLMEDİ**.
3. **LYSO'da Cherenkov duyarlılığı (bilgi alanı):** `TM.19` Frank–Tamm modeli 8 ana noktada ortalama `1,42–2,43` Cherenkov pe (`prompt_frac = 2,4–3,7 × 10⁻⁴`) üretmiştir. Cherenkov kapalı bilgi koşusu (`4 000` olay) merkeze göre `−4,18 .. +0,69 ps` fark vermiştir; istatistik dalgalanmadan ayrılmış kesin Cherenkov etkisi **ÖLÇÜLMEDİ**.
4. **Kilitli girdi ve model sınırları (`criteria_ks9.json`):** `Fast-LGSO` optiği/Cherenkov radyatörü ve `NaI:Tl = 38–40` kabulü `VARSAYIM`; `LYSO:Ce,Ca` (CPI ve TAC) `τ_r` değerleri makalede yok (`VARSAYIM`); `10 V` vs `16 V` OV SPTR farkı yalnız belirsizliğe yansıtıldı; çoklu Compton etkileşimi ve `FastIC+` akım-karşılaştırıcı tam devre transfer işlevi modellenmedi.
5. **Körlük statüsü:** Bu 9 ölçüm artık açıktır (`KS.10`); bundan sonra bu veri seti üzerinde yapılacak her karşılaştırma ve iyileştirme denemesi **`POST-HOC`** sayılır, yeni kör doğrulama değildir.


### 5.1. Körlüğün ve ölçütlerin sınırları (inceleme notu, 29 Aralık 2026; öngörü, ölçüt ve sonuç değişmedi)

- **Tam çift kör değildir.** Öngörüyü yazan ajan ölçülen değerleri görmedi. Girdileri, optik seçimini ve ölçütleri hazırlayan oturum ise makaleyi okumuştu.
- **Sarım modeli mühürden sonra seçildi.** Önce Geant4 `PolishedTeflon` düşünülmüştü; `TM.17` sonucundan sonra `ContactWrap`'e dönüldü. Gerekçe CTR'den bağımsız ışık toplama sınamasıdır ve öngörü koşusundan önce yazıldı.
- **Ölçütler önceki sınamalarla aynı değildir.** `K4` kapsaması burada 8 noktada 6 (%75), KS.6'da 10 noktada 8 (%80) idi. `K3` yalnız üç oranı sınar.
- **Bağımsız yeniden hesap:** `K1`–`K4`, `predictions_ks9.json` ve mühür dosyasından ayrı bir betikle yeniden hesaplandı; aynı sayılar ve aynı **FAIL** çıktı.

---

## 6. Doğrulama ve Yeniden Üretim

- Karşılaştırma ve kilit bütünlüğü komutları:
  - `python validation/ks9/compare_ks9.py`
  - `python validation/ks9/test_compare_ks9.py`
  - `run_tm_stage.py --stage ks10b --base 79e04ee`
- Bu rapor kabuk komutu yasağı bulunan oturumda yazıldığı için yukarıdaki doğrulama komutları bu oturumda çalıştırılmamıştır (**ÖLÇÜLMEDİ** — orkestratör tarafından çalıştırılacaktır).
