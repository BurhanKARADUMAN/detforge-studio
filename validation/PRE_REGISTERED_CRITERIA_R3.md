# Pre-Registered Validation Criteria — Round 3 (`PRE_REGISTERED_CRITERIA_R3.md`)

Bu dosya, Round 3 bağımsız ÖLÇÜM doğrulamaları için kabul ölçütlerini, model tanımlarını ve referans
kaynaklarını **hiçbir ölçülen sonuca (spektrum sayımı, pik alanı, FWHM) bakmadan** kilitler.
Yalnız Zenodo üst verisi (JSON), README ve lisans alanı incelendi; veri dosyaları **indirilmedi, açılmadı**.
`PRE_REGISTERED_CRITERIA.md` ve `PRE_REGISTERED_CRITERIA_R2.md` değiştirilmez. Bu dosya kilitlendikten sonra
değiştirilen her parametre/eşik **post-hoc** etiketlenir. Bu görevde (CV.1) hiçbir model KOŞULMADI.

Arama tarihi: 2026-12-23. Arama aracı: `fetch_allowed.py` üzerinden Zenodo REST API
(`https://zenodo.org/api/records?q=<sorgu>&size=12&access_status=open&type=dataset`), ardından aday kayıt
üst verisi (`/api/records/<id>`) ve README.

## Özet

| Kimlik | Veri | Durum |
|---|---|---|
| CV1-A | Zenodo 22799602 — BEGe HPGe, Th-228 nokta kaynak (HADES) | **SEÇİLDİ (koşullu: detektör boyutları atıf makalesinden alınacak)** |
| CV1-B | LYSO / NaI enerji spektrumu, tam kurulum bilgisiyle | **AÇIK VERİ BULUNAMADI** |
| CV1-C | SiPM crosstalk / afterpulse ölçümü, depoda kullanılmamış | **AÇIK VERİ BULUNAMADI** |

Üç bağımsız veri hedeflendi; yalnız bir tanesi şartları (açık lisans + kurulum bilgisi + depoda yeni) karşıladı.
Eksik kalanlar için eşik gevşetilmedi, kurulum bilgisi eksik veri "uygun" ilan edilmedi.

---

## CV1-A — HPGe (BEGe) Th-228 nokta kaynak, tam enerji piki verimi

### Kaynak kayıt (yalnız üst veri + README)
- **DOI:** `10.5281/zenodo.22799602` (Zenodo kaydı 22799602, yayın tarihi 2026-09-17), "Germanium energy spectra from a Th-228 source measurement at HADES".
- **Lisans:** CC-BY-4.0 (Zenodo `license.id = cc-by-4.0`). Atıf: DOI + README'deki [1–4] atıfları.
- **Dosyalar (md5, Zenodo bildirimi):** `README.md` `5f532ffc854d7c50cf6f758c5e8f784f`; `hades-th228-source-run.csv` `2ca3201649cfa030d597d7280963842b` (9 642 bayt); `hades-background-run.csv` `b6d3f1e12b0b88248b73f7ee46e280cf` (6 647 bayt). README SHA-256 (indirilen, yalnız README): `5523eb84e1e5f2828c255800e6266941a4ced782cdc481171f4bddf18ade33d2`.
- **Depoda önceki kullanım:** yok (depoda `22799602` aranıp bulunmadı; Th-228/HADES/BEGe için kullanılan veri yok).
- **Boyut:** ≈ 16 kB CSV; büyük indirme yok. İndirme betiği: `scripts/fetch_hades_th228.py` (yazıldı, bu görevde **çalıştırılmadı**). Yalnız `zenodo.org`'a bağlanır, yukarıdaki md5 değerlerini ve CSV boyutlarını doğrular, git'e girmeyen `validation/data/zenodo_22799602/` altına `PROVENANCE.json` (SHA-256) ile yazar. Veri depoya konmaz.

### Belgelenmiş kurulum (README'den)
- Dedektör: BEGe diyot **B00000B** (GERDA Faz II, 30 zenginleştirilmiş BEGe'den biri; özellikleri atıf [3]: Agostini vd., Eur. Phys. J. C 79 (2019) 978, doi:10.1140/epjc/s10052-019-7353-8).
- Kaynak: **Th-228 nokta kaynak**, simetri ekseninde, kaynağa bakan **uç plakanın 41 mm üstünde**.
- Aktivite: **≈ 6,3 kBq** (2021-01-18), 2013-11-01 tarihindeki 87 kBq'den **ekstrapole** edilmiş.
- Kaynak koşusu: 61 200 s (**DAQ ölü zamanı dahil**); arka plan koşusu: canlı süre 190 800 s.
- Kalite kesimleri (pile-up, fiziksel olmayan olaylar) yalnız kaynak koşusuna uygulanmış; `counts_after_qc` ve `counts_before_qc` ikisi de verilmiş.
- Bölme: 475 aralık, 0–3992 keV, aralıklar 8 keV, çizgi çevresinde 16/24/32 keV; sayımlar ham (canlı süreye ve aralık genişliğine normalize EDİLMEMİŞ).

### BİLİNMEYEN / README'de OLMAYAN kurulum değişkenleri
1. Kristal çapı, yüksekliği, kontak/oluk (groove) geometrisi, ölü katman (n+ ve p+) kalınlıkları: README'de **yok**; yalnız atıf [3]'te. Çalıştırmadan önce atıf [3]'ün açık erişimli metninden okunacak ve kaynağı + sayfa/tablo numarası bu dosyaya **ek (addendum)** olarak, sonuca bakmadan yazılacak. Açık erişimli metinde bulunamazsa CV1-A için mutlak/göreli verim ölçütü **DEĞERLENDİRİLMEDİ** olarak raporlanır (varsayılan değer uydurulmaz).
2. Kaynak kapsülleme/destek malzemesi, kriyostat pencere/uç plaka kalınlığı: **bilinmiyor**; boyutlar kaynağından okunamıyorsa süpürme (sweep) yapılır ve tüm aralık raporlanır, tek en iyi değer seçilmez.
3. Canlı süre: kaynak koşusu süresi ölü zaman **dahil** verilmiş; ölü zaman oranı **ÖLÇÜLMEDİ**. Mutlak verim testinde bu, bilinmeyen bir sistematik olarak raporlanır.

### Model parametreleri ve kaynakları (kilitli)
- Geometri: yukarıdaki kurulum; boyutlar atıf [3]'ten (bkz. BİLİNMEYEN-1). Kaynak–dedektör mesafesi 41 mm sabit; duyarlılık süpürmesi ±1 mm.
- Etkileşim fiziği: depodaki mevcut LOD-0 / Geant4 yolu; **hiçbir parametre veri görüldükten sonra ayarlanmaz**.
- Nükleer veri (çizgi enerjileri, emisyon olasılıkları, Th-228 zincir dallanma oranları): değerlendirilmiş veri (LNHB-DDEP veya ENSDF); sayısal tablo çalıştırmadan önce kaydedilip SHA-256 ile dosyalanır. Bu dosyada bilerek sayı verilmez (veri tabanından alınmadan yazılmaz).
- Kaskad (gerçek tesadüf) toplamı: Th-228 → Ra-224 → … → Tl-208 zincirinde çoklu γ emisyonu vardır; 41 mm'de kaskad toplamı **model tarafından olay-bazlı olarak** (aynı olaydaki tüm γ'lar birlikte) üretilmelidir. Kaskad toplamı olmayan bir model bu ölçüt için **geçerli değildir** (sonuç "DEĞERLENDİRİLMEDİ").
- Aktivite bozunum kontrolü (yalnız tutarlılık): 87 kBq (2013-11-01) → 2021-01-18, Th-228 yarı ömrü ≈ 1,9116 y (yaklaşık 7,21 y) ile ≈ 6,4 kBq; README'deki ≈ 6,3 kBq ile uyumlu. Mutlak testte README değeri (6,3 kBq) kullanılır; belirsizliği ±5 % varsayılır ve bu **varsayım** olarak etiketlenir.

### Sabit ölçüt (sonuca bakmadan kilitli)
Pik seti (aday): Th-228 zincirinden 238,6; 583,2; 860,6; 2614,5 keV. Net alan: kaynak koşusu `counts_after_qc` − arka plan koşusu sayımı × (61 200 / 190 800); pik penceresi ve doğrusal yan-bant arka planı, **model sonuçlarından bağımsız olarak**, her pik için **çizgi enerjisi ± 2 aralık** ve komşu 2'şer aralık (çizgi çevresindeki 16–32 keV genişlikli aralıklara göre kayarak) şeklinde tanımlıdır.

- **A1 (göreli verim, birincil):** Her pik için `R(E) = N_net(E) / I_γ(E)`; `R(E)/R(238,6 keV)` oranı (modelin kaskad toplamlı tam enerji pik verimi oranıyla) karşılaştırılır. **Geçer** ⇔ dört pikin hepsinde `|R_model/R_ölçüm − 1| ≤ 0,15`.
- **A2 (mutlak verim, ikincil):** `ε_abs(E) = N_net / (I_γ · A · t)`, `t = 61 200 s` (üst sınır; ölü zaman düzeltmesi yok), `A = 6,3 kBq`. **Geçer** ⇔ tüm piklerde `|ε_model/ε_ölçüm − 1| ≤ 0,25`. Bu ölçüt ölü zaman ve ekstrapole aktivite nedeniyle daha gevşektir; ölçüt eşiği veri görülmeden **kilitlendi**, sonradan gevşetilmez.
- Sonuç FAIL ise FAIL olarak raporlanır; eşik/pencere değiştirilirse **post-hoc** etiketlenir. `counts_before_qc` yalnız duyarlılık analizi olarak ayrıca raporlanır, ölçütü belirlemez.

### Dışlama kuralları (kilitli)
- Net alan istatistik belirsizliği > %20 olan veya arka plan çıkarımı net alanın > %30'u olan pik dışlanır; dışlanan pik ve gerekçe raporlanır (sessizce atılmaz).
- 510,8 / 511 keV (Tl-208 çizgisi ile annihilasyon örtüşmesi) ve diğer örtüşen çizgiler ölçütte KULLANILMAZ.
- Dört pikten **en az üçü** değerlendirilemezse A1 "DEĞERLENDİRİLMEDİ" olur (geçti sayılmaz).
- Boyut/ölü katman değerlerinin makalede bulunamaması → ilgili ölçüt "DEĞERLENDİRİLMEDİ" (bkz. BİLİNMEYEN-1).

---

## CV1-B — LYSO / NaI (veya benzeri sintilatör) enerji spektrumu

**AÇIK VERİ BULUNAMADI** (kurulum bilgisi tam + açık lisans + depoda yeni + ölçüm).

Aranan sorgular (Zenodo, `type=dataset`, `access_status=open`):
`LYSO energy spectrum Cs-137` · `NaI(Tl) gamma spectrum measurement` · `LaBr3 energy resolution spectrum` ·
`LYSO crystal SiPM energy resolution gamma` · `scintillator pulse height spectrum Cs-137 Co-60 NaI` ·
`gamma spectrum detector calibration sources raw spectra` · `CeBr3 OR LaBr3 OR NaI detector measured spectrum Cs-137 resolution` ·
`Cs-137 FWHM scintillation detector measured SiPM readout` · `scintillator energy resolution Cs-137 662 keV crystal dimensions photomultiplier measured spectra` ·
`NaI(Tl) 3x3 inch Cs-137 Co-60 spectra` · `LYSO OR LSO OR BGO Cs-137 spectrum measured`.

İncelenen ve **dışlanan** adaylar (yalnız üst veri/README):
- `10.5281/zenodo.24367014` (CeBr3 spektrumları, CC-BY-4.0): kristal boyutu, kaynak–dedektör geometrisi, okuma zinciri üst veride yok; veri seti pik-alanı tahmin yöntemi içindir. Kurulum eksik → dışlandı.
- `10.5281/zenodo.17725532` (NaI, 1L BABY aktivasyon folyoları; CC-BY-4.0): tek 740 MB zip, README/geometri üst veride yok; büyük indirme izni yok → dışlandı (içeriği incelenmedi).
- `10.5281/zenodo.20411159` (HPGe/NaI/LaBr/CeBr verim eğrileri, CC-BY-4.0): verim eğrileri **PENELOPE simülasyonu**, ölçüm yalnız arka plan spektrumu → ölçüm ölçütü olamaz; ayrıca PENELOPE girdileri yok → dışlandı.
- `10.5281/zenodo.12743229` (CeBr3 + organik sintilatör, backscatter gating; CC-BY-4.0): 1,07 GB ham liste-modu, amaç farklı → dışlandı.
- `10.5281/zenodo.8037239` (CLYC + SiPM): **lisans alanı boş (`None`)** → dışlandı.
- `10.5281/zenodo.20032395` (mobil gamma spektrometrisi): saha/hava-taşıtı ölçümü, kristal ve geometri bu görev için yetersiz → dışlandı.
- `10.5281/zenodo.23512976`, `10.5281/zenodo.21915527`, `10.5281/zenodo.14520936`, `10.5281/zenodo.10639136`: **depoda zaten kullanılıyor** → dışlandı.
- `10.5281/zenodo.15132315` (LaBr3 simülasyonu): ölçüm değil → dışlandı.

## CV1-C — SiPM crosstalk / afterpulse

**AÇIK VERİ BULUNAMADI** (depoda daha önce kullanılmamış + ölçüm + kurulum tam).

Aranan sorgular: `SiPM crosstalk afterpulsing measurement` · `SiPM dark count crosstalk characterization dataset` ·
`SiPM afterpulse crosstalk probability waveform` · `SiPM single photoelectron spectrum waveforms` ·
`optical crosstalk dark count rate SiPM Hamamatsu measured` · `silicon photomultiplier gain breakdown voltage crosstalk afterpulse data`.

İncelenen/dışlanan: `10.5281/zenodo.10639136` ve `10.5281/zenodo.14520936` (depoda kullanılmış; bkz. R1/R2, `benchmark.json`);
`10.5281/zenodo.10639303` (parazitik eleman kestirimi: crosstalk/afterpulse ölçümü değil, devre parametresi; üst veriyle crosstalk ölçütü tanımlanamadı → dışlandı);
`10.5281/zenodo.11442571` (çoğullanmış SiPM + sintilatör, konumlama için sinir ağı eğitim verisi; 2,5 GB, crosstalk/afterpulse tanımlı değil → dışlandı);
`10.5061/dryad.qv9s4mwkj` (SiPM zamanlama; Dryad, izinli indirme listesinin dışında → dışlandı);
`10.5281/zenodo.5786136` (SiPM plastik sintilatör doz hızı; crosstalk/afterpulse yok → dışlandı).

---

## Not: çalıştırma aşaması (bu görev kapsamında DEĞİL)
- Model koşulmadı; hiçbir ölçülen sayı okunmadı. CV1-A için sonraki adım: atıf [3]'ten boyutların ek (addendum) olarak kilitlenmesi, ardından `scripts/fetch_hades_th228.py` ile ≈16 kB'lık iki CSV'nin indirilmesi (md5 uyuşmazlığında betik durur; veri değişmişse CV1-A "DEĞERLENDİRİLMEDİ" olur).
- Boyut eki (addendum) yazılmadan indirme betiği çalıştırılırsa, sonraki geometri seçimi **post-hoc** etiketlenir.
- CV1-B ve CV1-C için bu turda uygun veri yoktur; bu sonuçlar sahte bir "üçüncü veri" ile doldurulmadı.

---

## EK TM.3 — LYSO uçtan okumalı CTR: Cramér-Rao alt sınırı (TM.2) ile sınama (2026-12-23, koşudan ÖNCE yazıldı)

Bu ek yukarıdaki satırları değiştirmez. Koşudan önce kilitlendi; sonradan değişen her şey **post-hoc** etiketlenir.
Sınanan model: `df_engine_lod0::timing_crlb::time_resolution_bound` (TM.2). Model bir **alt sınırdır**: gerçek CTR
ondan küçük olamaz. Optik geçiş süresi yayılması anlık alınır (sınırı yalnız küçültür, geçerliliği bozmaz).
Foton sayısı olay başına sabit ortalama `N = 0,511 MeV · LY · LCE · PDE` alınır (Jensen: Poisson dağılımlı N ile
sınır daha büyük olurdu, yani sabit N yine geçerli alt sınırdır). Crosstalk, DCR, elektronik gürültü yok (yalnız ekler).

### TM3-A — Yakymenko vd. 2025 (seçildi)
- **Kaynak:** Yakymenko vd., East Eur. J. Phys. 4 (2025) 661–666, DOI `10.26565/2312-4334-2025-4-71` (CC-BY-4.0);
  ham veri eşi Zenodo `10.5281/zenodo.21915527`. Depodaki `e_ctr_lyso` kıyası (tam LOD-0 benzetimi) bu kaynağı zaten
  kullanıyor; TM.3 farklı bir modeli (TM.2 CRLB) sınar, bağımsız veri değildir. Bu sınırlama raporlanır.
- **Düzenek (makaleden, `examples/lyso_2x2x3_afbr_ctr.dfproj.json` üzerinden):** 2×2×3 mm³ parlatılmış LYSO:Ce,
  2×2 mm² yüzeyden uçtan okuma, 300 µm PTFE, Meltmount; Broadcom AFBR-S4N44P014M @ 39 V; Na-22 511 keV.
- **Ölçülen:** CTR = **226,86 ps FWHM** (N = 735 çift), depodaki `docs/VALIDATION.md` kaydından.
- **Veri sayfası parametreleri:** AFBR-S4N44P014M PDE %54 (420 nm), SPTR ≈ 70 ps FWHM (σ ≈ 30 ps):
  `library/sensors/broadcom_afbr_s4n44p014m/component.json` `datasheet_ref`. Bu oturumda çevrimiçi doğrulanmadı.
- **DOI'li kaynağı olmayan parametreler → tarama (varsayım aralıkları, sonuç görülmeden seçildi):**

| Parametre | Merkez (depo kütüphanesi) | Tarama |
|---|---|---|
| τ_d (ns) | 40 | 36, 40, 44 |
| τ_r (ns) | 0,070 | 0, 0,070, 0,100 |
| ışık verimi LY (ph/MeV) | 32 000 | 25 000, 32 000, 40 000 |
| ışık toplama LCE | 0,45 (`optical_collection_eff`) | 0,30, 0,45, 0,60 |
| PDE | 0,54 | 0,45, 0,54 |
| SPTR σ (ns) | 0,030 | 0,030, 0,050, 0,080 |

- **Ölçüt (kilitli):**
  - **TM3-A-C1 (birincil):** merkez noktada `CTR_sınır ≤ 226,86 ps` ⇒ PASS; aksi FAIL (alt sınır ölçümü aşıyor = model hatası).
    Merkez noktada sınır hesaplanamazsa (`method = trivial`) sonuç DEĞERLENDİRİLMEDİ olur, PASS sayılmaz.
  - **TM3-A-C2 (raporlanır, geçti/kaldı değil):** taramanın tamamında tahmin aralığı `[min, max] CTR_sınır` ve sınırın
    ölçümü aştığı ızgara noktalarının oranı. Aşan noktalar "ölçümle dışlanan parametre bölgesi" olarak raporlanır, FAIL sayılmaz.
  - `CTR_ölçüm / CTR_sınır(merkez)` oranı yalnız raporlanır; eşik yok.
- Koşu: `cargo run --release -p df-engine-lod0 --example tm3_ctr_bound` → `validation/tm3/results_tm3.json`. Tek koşu.

### TM3-B — ikinci yayımlanmış LYSO uçtan okumalı CTR ölçümü
**DEĞERLENDİRİLMEDİ.** Bu oturumda web araması, PubMed ve `fetch_allowed.py` izin almadı. Aday makalelerin DOI'si ve
tablo değerleri (boyut, τ, LY, PDE, SPTR, ölçülen CTR) okunamadı. Hafızadan sayı yazılmadı; TM3-B ölçütü sahte bir
"ikinci veri" ile doldurulmadı. Görevin "en az iki ölçüm" şartı bu yüzden **karşılanmadı**.


---

## EK TM.4 — TM3-B: bağımsız ikinci LYSO CTR ölçümü (2026-12-23, koşudan ÖNCE yazıldı)

Bu ek yukarıdaki satırları değiştirmez. **KÖR DEĞİL:** ölçülen CTR değerleri kilitlemeden önce biliniyordu; parametre
merkezleri ve aralıklar sonuç görülmeden seçildi ama ölçümü bilen biri tarafından. Sonradan değişen her şey **post-hoc** etiketlenir.
Kilit dosya: `validation/tm4/criteria_tm4.json` (SHA-256 `51ee4e12a353d8d6ed62cb3de88cd5ac280d0332b07404d15846a8abe9bba505`;
koşu bu dosyayı okur ve özetini sonuca yazar). Tek koşu: `cargo run --release -p df-engine-lod0 --example tm4_ctr_validate`.

- **Kaynak:** Nadig vd., Phys. Med. Biol. 68 (2023) 075002, DOI `10.1088/1361-6560/acbde4` (CC BY 4.0). TM3-A'dan (Yakymenko) bağımsız
  grup, kristal, sensör ve okuma. Değerler görev metninde makaleden aktarıldı; bu oturumda makale çevrimiçi yeniden doğrulanmadı.
- **Düzenek:** LYSO:Ce,Ca (TAC, class B), Teflon, Meltmount n = 1,582, uçtan okuma, Broadcom AFBR-S4N33C013 (3×3 mm², 30 µm SPAD),
  yüksek frekanslı okuma, 37 V, 16 °C, Na-22, fotopik ±2σ.
- **Ölçülen CTR (Tablo 2):** 2×2×3 mm³ Teflon **67 ± 2 ps**; 3×3×19 mm³ Teflon **108 ± 2 ps** (FWHM).
- **Makaleden doğrudan:** τ_d (Teflonlu 2×2×3 etkin) 33 ns [çıplak etkin 34, tek üstel 36]; τ_r Teflonlu 2×2×3 = 176 ps
  (ışık taşınmasını içerir); SPTR 72 ps FWHM ölçülen (σ = 30,6 ps), 67 ps içsel (σ = 28,5 ps); PDE %54 @ 420 nm, 5 V aşırı gerilim.
  Ürün beklentisi 34 500 ph/MeV, göreli ölçüm ≈ 40 000 ph/MeV.
- **Optik geçiş iki kez sayılmaz:** Teflonlu τ_r ışık taşınmasını zaten içerir; bu yüzden `OpticalTransit::instant()` kullanılır
  ve τ_r tek yükselme terimidir.
- **Makalede olmayan / ÖLÇÜLMEDİ → tarama:**
  - 37 V'taki PDE (5 V aşırı gerilimdeki %54 bilinen): merkez 0,54, aralık 0,45–0,60 (aşırı gerilim farkı iki yönde olabilir).
  - LCE: makalede yok. 2×2×3: merkez 0,45 (TM.3 ile aynı kural), aralık 0,30–0,60. 3×3×19: merkez 0,30, aralık 0,15–0,45
    (uzun kristalde daha düşük; kaynaksız varsayım).
  - Işık verimi: merkez 37 250 (iki değerin orta noktası), aralık 34 500–40 000.
  - τ_d: merkez 33, aralık 33–36 ns (3×3×19 için ayrı değer yok, aynı alınır).
  - τ_r 2×2×3: merkez 0,176, aralık 0,150–0,200 ns (belirsizlik yok → ±%15 varsayım).
    τ_r 3×3×19: **ölçülmedi**; merkez 0,176 (tek Teflonlu ölçüm; uzun kristal için iyimser olması beklenir), aralık 0,176–0,600 ns.
  - SPTR σ: merkez 30,6 ps, aralık 28,5–35 ps.
  - Sensör darbe yükselmesi (yalnız tam benzetim): merkez 0,2, aralık 0,1–0,5 ns. Sabit: düşme 2 ns, 50 Ω, 3 GHz, gürültü 0, CFD %2.
- **Modelde olmayan (sonucu iyimserleştirir, sınanmayacak):** 3×3×19 için DOI kaynaklı olay-bazlı zaman kayması (motorda yok),
  elektronik gürültü, crosstalk, DCR, SiPM doygunluğu, 37 V'ta darbe şekli.
- **Ölçütler (kilitli):**
  - **C1 (her nokta):** merkezde Cramér-Rao alt sınırı (`time_resolution_bound`, N = round(0,511·LY·LCE·PDE)) ≤ **69 ps** (2×2×3) ve ≤ **110 ps** (3×3×19);
    yöntem `trivial` ise NOT_EVALUATED.
  - **C2 (her nokta, ayar yok):** mevcut tam CTR benzetimi (`run_timing_optical`, CFD %2, Poisson N, √2·FWHM) için
    ölçüm, 2⁷ aralık köşesinin [min, max] aralığında **ve** merkez tahmin ölçümden en çok **%25** sapıyor ⇒ PASS. Genel C2 yalnız iki nokta da PASS ise PASS.
  - FAIL çıkarsa model/ölçüt/aralık değiştirilmez; olası neden ve sınanıp sınanmadığı raporlanır.


---

## EK TM.5 — post-hoc: TM.4 A noktası (2×2×3, 67 ps) C1 FAIL nedeni (2026-12-23, koşudan ÖNCE yazıldı)

**Tüm içerik post-hoc'tur:** TM.4 sonucu (A: CRLB 82,3 ps > 69 ps, C1 FAIL) bilinerek yazıldı. Bu ek yukarıdaki satırları, TM.4 ölçütünü,
sonucunu ve `validation/tm4/criteria_tm4.json` kilidini DEĞİŞTİRMEZ. Model ölçüme ayarlanmaz; her hipotez ayrı bir "ya şöyle olsaydı"
senaryosudur, bir düzeltme değildir. Kilit dosya: `validation/tm5/criteria_tm5.json`
(SHA-256 `a8e344674537bb25fa9449d4110b8ddc742dd1e59836828d75a6e8b108721df7`; koşu TM.4 kilidini de okur ve özetini sonuca yazar).
Tek koşu: `cargo run --release -p df-engine-lod0 --example tm5_postmortem` → `validation/tm5/results_tm5.json`.

**Mantık:** Cramér-Rao sınırı geçerli bir alt sınırdır; 82,3 ps > 67 ps ise merkez girdilerden en az biri fazla kötümserdir
(ya da sınırın dışında bir fizik, ör. anlık foton, vardır). Hangisi olduğu aşağıdaki hipotezlerle ayrılır.

**Kod:** `timing_crlb.rs` → `fisher_per_pe_mix` / `time_resolution_bound_mix`: çok üstelli yükselme (ağırlıklı yoğunluk karışımı,
Fisher bilgisi karışım yoğunluğundan hesaplanır) ve anlık foto-elektron oranı. Ağırlık 1 ve anlık oran 0 iken eski tek üstel API ile
bit-düzeyinde aynı; eski kodla kaydedilmiş değerlerle ve bağımsız yamuk-kuadratür integraliyle testlenir.

**Hipotezler (merkez girdiler TM.4 kilidinden; yalnız belirtilen girdi değişir):**
- **H1** tek üstel τ_r = 176 ps yanlış biçim. Nadig vd. Tablo 3 (DOI `10.1088/1361-6560/acbde4`, Teflonlu PMI1X024, görev metninden aktarıldı,
  makale yeniden okunmadı): çift üstel yükselme 26 ps %49,93 + 266 ps %50,07 (ortalama 146 ps; tek üstel 176 ps).
- **H2** SPTR: TM.4 merkezi σ = 30,6 ps (72 ps ölçülen). İçsel 67 ps FWHM ⇒ σ = 67/2,3548 = 28,45 ps.
- **H3** foto-elektron sayısı N = 0,511·LY·LCE·PDE: LY 34 500–40 000, LCE 0,30–0,70, PDE 0,54–0,63. Üst köşe (40 000; 0,70; 0,63) ve orta
  (37 250; 0,50; 0,585) noktaları, ayrıca 3×3×3 ızgarada sınırın ≤ 69 ve ≤ 67 ps olduğu nokta sayısı. LCE 0,70 ve PDE 0,63 için kaynak yok.
- **H4** modelde anlık (Cherenkov) foto-elektron yok. Sayı için kaynak YOK; **değer uydurulmaz**. Yalnız ters hesap: sınırı 67 ps'ye
  indirmek için gereken anlık foto-elektron sayısı N_p (N_toplam = N + N_p, anlık yoğunluk = SPTR gaussu, bisection) "gereken değer" diye yazılır.
  Bu gerçek bir Cherenkov verimi iddiası değildir.

**Senaryolar:** base, H1, H2, H3(üst), H3(orta), H1+H2, H1+H3(üst), H2+H3(üst), H1+H2+H3(üst), H1+H2+H3(orta); her biri için CRLB merkezi ve
gereken N_p (H4). Aynı girdilerle B (3×3×19, 108 ps) da verilir (H3 değerleri B için de aynı mutlak değerler; LCE 0,70 19 mm için sorgulanabilir).

**Tam benzetim (yalnız merkez, tek koşu, kilitteki tohum):** motor çift üstel yükselmeyi desteklemez, bu yüzden H1 içeren senaryolar
tam benzetimde **SINANAMAZ**; H1 içermeyenler için merkezde CTR bildirilir. Köşe taraması yeniden koşulmaz.

**Raporlananlar (geçti/kaldı değil):**
- A: CRLB ≤ 69 ps (TM.4 limiti, değişmez) ve ≤ 67 ps olan senaryolar; tam benzetim merkez sapması ≤ %25 olanlar.
- **B bozulma tanımı (önceden):** B için CRLB merkezi > 110 ps olursa ya da tam benzetim merkez sapması %25'i aşarsa (TM.4'te %15,6) senaryo B'yi bozuyor sayılır;
  A'yı düzeltip B'yi bozan senaryo açıkça yazılır.
- Hiçbir senaryo "doğrulandı" diye yazılmaz; yalnız "veriyle uyumlu / uyumsuz / sınanamadı". Sınır ölçümü açıklasa bile, açıklayan girdinin
  gerçekte olduğunu göstermez (birden çok girdi aynı etkiyi verebilir; ölçümden ayrılamazlar).
- Beklenen sınırlama: CRLB bir alt sınırdır; bir senaryo sınırı 67'nin altına indirse bile ölçümün o senaryoyla gerçekleştiği kanıtlanmaz.


---

## EK TM.7 — LCE'yi ölçüme bakmadan hesapla, sonra CTR'yi öngör (2026-12-24, koşudan ÖNCE yazıldı)

**KÖR DEĞİL:** ölçülen CTR (67 ve 108 ps) ve TM.4–TM.6 sonuçları kilitten önce biliniyordu. Bu ek yukarıdaki satırları, TM.4 ölçütünü ve
`validation/tm4/criteria_tm4.json` kilidini DEĞİŞTİRMEZ. Kilit dosya: `validation/tm7/criteria_tm7.json`
(SHA-256 `414a4d8859b86f853aa2102e4872814b6bece1c1de432923c91d4b3262b97bc9`). TM.4 kilidi (SHA-256 `51ee4e12a353d8d6ed62cb3de88cd5ac280d0332b07404d15846a8abe9bba505`) yalnız okunur.

**Amaç:** TM.5'te belirleyici girdi LCE'ydi ve şimdiye dek varsayılmıştı (0,45 ve 0,30). Burada LCE ve optik geçiş süresi dağılımı
`crates/df-optics` ile **optik girdilerden** hesaplanır; **LCE hiçbir koşulda CTR ölçümüne göre seçilmez veya ayarlanmaz.**
Optik koşu (`df-optics/examples/tm7_lce.rs`) ölçülen CTR'yi hiç okumaz; sonra `df-engine-lod0/examples/tm7_ctr.rs` hesaplanan LCE ve
geçiş dağılımıyla CTR'yi bir kez öngörür.

**Geometri:** A = 2×2×3 mm³, B = 3×3×19 mm³ LYSO; uçtan okuma (+Z yüzü); sensör 3×3 mm² (A'da kristal yüzü 2×2 tamamen kapsanır, B'de yüz = sensör);
Meltmount n = 1,582 (görev metninden aktarıldı, makale yeniden okunmadı); Teflon sarım. Yayılım: hacimde uniform, izotrop (DOI yok).
Optikte PDE = 1; LCE = sensör yüzüne geçen / yayılan. PDE ayrı çarpan (N = 0,511·LY·LCE·PDE).

**Optik girdiler ve kaynakları (merkez [aralık]):**
- n_kristal 1,81 [1,81–1,82]: `library/scintillators/lyso_ce/component.json` (1,81) ve `df-optics` `common_media::lyso` (1,82); ikisi de atıfsız.
- Emilim uzunluğu 420 mm [100–1000]: **KAYNAKSIZ** (`common_media::lyso` yorumunda "datasheet", atıf yok).
- Saçılma uzunluğu 200 mm [100–10 000]: **KAYNAKSIZ** (`common_media::lyso` Rayleigh 200 mm, atıf yok). Eski motor saçılmayı uygulamıyordu; TM.7 için eklendi (Rayleigh 1+cos²θ).
- Teflon yansıtıcılığı 0,95 [0,90–0,99]: `library/optics/analytic_rough_teflon.csv` başlığı R_ptfe=0,95 (analitik varsayım, ölçüm değil) → **KAYNAKSIZ**, tarama.
- Yüzey: kristal–hava arayüzü pürüzlü σ_α = 0,20 rad [0–0,20] ve hava aralığı var [var/yok]: aynı CSV başlığı ("micro-rough 0,20, air-coupled"); Nadig'in yüzey durumu bilinmiyor → **KAYNAKSIZ**, tarama (yok = optik temaslı, iyimser uç).
- Modelde olmayan: dalga boyu bağımlılığı (Meltmount dispersiyonu dahil), SiPM pencere/epoksi katmanı, Teflon sarım aralığı/kalınlığı, DOI.
- Tarama: 6 optik eksen × 2 uç = 2⁶ = 64 köşe, her nokta için (köşe 2·10⁵ foton, merkez 2·10⁶, tohum 20230224).

**Optik-dışı girdiler:** LY, PDE, SPTR, τ_d, sensör yükselmesi ve sabitler TM.4 kilidinden aynen. Yükselme (çıplak kristal): tek üstel 0,070 ns [0–0,176]
(merkez `component.json` rise_time_ns, atıfsız; üst uç Nadig Teflonlu tek üstel 0,176 ns, taşımayı içerdiği için üst sınır). **Sapma (açık):** görev "TM.6 çift üstel yükselme,
çıplak kristal değerleri" dedi; çıplak kristal çift üstel değerleri depoda YOK ve makale okunamadı (doi.org yönlendirmesi izinli listede değil) → **ÖLÇÜLMEDİ/kaynaksız**.
Teflonlu 26/266 ps değerleri taşımayı içerir, iki kez sayılmaz, kullanılmaz.

**CTR aralığı (LCE'ye göre seçim):** 64 optik köşeden LCE'si en düşük ve en yüksek olan köşe seçilir (CTR'ye hiç bakılmaz); 6 optik-dışı parametre ×
{LCE_min durumu, LCE_max durumu} = 2⁷ köşe. Her köşenin geçiş dağılımı kendi optik durumundan gelir. Aralık, ortak 12-eksenli tüm köşeleri kapsamaz (optik durum yalnız iki uçla temsil edilir).

**Doğrulama testleri (koşudan önce, `crates/df-optics/tests/tm7_validation.rs`):** emilimsiz ve R = 1'de foton korunumu (soğurulan = kaçan = 0, tüm fotonlar sensöre ya da cilalı TIR tuzağına; kaba/temaslı/saçılmalı varyantlarda tuzak 0),
bağımsız katı-açı sınırı (R = 0, eşleşmiş bağlama: LCE = yüzün ortalama katı açı oranı, sayısal kareleme), foton sayısı artınca 1/√N yakınsama, aynı tohumla bit-düzeyinde tekrar, R ve emilimde tekdüzelik, varsayılan seçeneklerin eski `simulate` ile aynılığı.

**Ölçütler (kilitli, koşu 1 kez):**
- **C2 (her nokta, ayar yok):** tam CTR benzetimi (`run_timing_optical`, CFD %2, Poisson N, √2·FWHM): ölçüm 2⁷ köşenin [min, max] aralığında **ve** merkez tahmin ölçümden en çok **%25** sapıyor ⇒ PASS. Genel PASS yalnız iki nokta da PASS ise.
- CRLB (`time_resolution_bound`, tek üstel yükselme + hesaplanan geçiş) yalnız bilgi; yöntem `trivial` ise NOT_EVALUATED.
- FAIL çıkarsa LCE, aralık, model ve ölçüt değiştirilmez; olası neden ve sınanıp sınanmadığı raporlanır.

## EK KS.1 — KÖR SINAMA, adım 1: öngörüyü kilitle (2026-12-24, koşudan ÖNCE yazıldı)

**Kaynak düzenek:** Gundacker 2020, DOI 10.1088/1361-6560/ab63b4 (Teflon sarım ≥3 kat, Meltmount n=1,582, uçtan okuma, 511 keV, 3,5 GHz / 40 GS/s, lider kenar eşiği taranıp en iyisi). 11 CTR noktası (P1–P8 LSO:Ce:0.4%Ca 2×2×3 mm³ + 8 SiPM; P9 LYSO:Ce, P10 LSO:Ce:0.2%Ca 2×2×3, P11 LSO:Ce:0.2%Ca 2×2×20; üçü FBK NUV-HD) ve 3 ışık aktarım verimi (L1 Meltmount 1,582; L2 n=1,42; L3 hava n=1,0). Girdiler ve belirsizlik varsayımları: `validation/ks1/criteria_ks1.json`.

**Kör durum:** ölçülen değerler verilmedi; mühürlü cevap dosyasının SHA-256 özeti `c9fd3dbb3aeeabda21041febd8683bfce999462e67c94fce5659f752b2983fd7`. Cevap aranmadı. Makaleden bulanık bir CTR anımı olabilir (hafıza sızıntısı olabilir); hiçbir girdiye kullanılmadı.

**Model:** TM.8, değiştirilmedi (lider kenar + en iyi eşik, DOI açık). Tek koşu. Öngörü merkez + %68 + %95 aralık: `validation/ks1/predictions_ks1.json` (SHA-256 `MEASURED_R3.md` içinde).

**Ölçütler (kilitli, aynen):**
- **K1:** ortanca mutlak sapma %15'i ve 11 noktanın en az 9'unda %25'i aşmaz.
- **K2:** P1–P8 sıralamasında Spearman ≥ 0,7.
- **K3:** L1 %15 içinde.
- **K4:** %68 aralıklar 11 noktanın 5 ile 10 arasını kapsar.

Bu görev karşılaştırma yapmaz; PASS/FAIL yazılmaz. Sonuç: **MÜHÜR AÇILMADI**. FAIL çıkarsa model, girdi, aralık ve ölçüt değiştirilmez.

---

## EK CV.4 — CV1-A HPGe: geometri ve nükleer veri kilidi (2026-12-24, sayım sütunları okunmadan ÖNCE yazıldı)

Bu ek yukarıdaki A1/A2 ölçütlerini, pencereleri ve dışlama kurallarını **değiştirmez**. Yalnız BİLİNMEYEN-1 ve "Model parametreleri" maddelerini doldurur.
Bu ekin yazıldığı anda `counts_*` sütunları hiç okunmamıştı (yalnız başlık, satır sayısı ve bin kenarları görüldü). Sonradan değişen her şey **post-hoc** etiketlenir.

**Geometri:** `validation/r3/GEOMETRY_ADDENDUM.md` (Agostini vd., arXiv:1901.06590, EPJC 79 (2019) 978; GD00B = B00000B): çap 73,96 mm, yükseklik 29,46 mm, oluk iç/dış çap 15/21 mm, derinlik 2 mm,
n+ tam yük toplama derinliği 1,04 mm (merkez; tarama 0,89–1,19 mm = +0,15/−0,15). Uç plaka Al 1,5 mm (tarama 1–3), kristal–plaka aralığı 5 mm (tarama 3–10): makalede bulunamadı, benzer BEGe'den (arXiv:1012.5200) **yalnız merkez varsayım**.
Kaynak uç plakanın 41 mm üstünde, eksende. Etkin hacim oranı 0,880 (Tablo 9) yalnız geometri tutarlılık tanısıdır, kapı değildir.

**Nükleer veri:** `validation/r3/nuclear_data_th228.json`, SHA-256 `71ec888abbb7ef4a92d197dcef8950e604de43c180cab192801e6922bebd3135`.
IAEA/BIPM-5 değerleri (görev metninden, bu oturumda çevrimiçi doğrulanmadı): Pb-212 238,632 keV %43,6; Ra-224 240,986 keV %4,12 (238,6 penceresine girer, modele EKLİ);
Bi-212 727,33 keV %6,74 ve 1620,74 keV %1,51; Tl-208 583,187 %85,0; 860,56 %12,5; 2614,511 %99,79; 277,37 %6,6; 510,7 %22,6. Tl-208 dalı 0,3594 (DDEP, doğrulanmadı; tarama ±0,001).
Kaskad: Tl-208 için yalnız listelenen beş çizgiden türetilen seviye şeması (olay bazlı; beta beslemesi 22,6/19,1/55,8/2,29/0,21 %); diğer çekirdeklerin çizgileri bağımsız tek-gama olayı. Zincir kalıcı dengede.

**Model (kilitli):** `df_engine_lod0::hpge_cascade` — silindirik Ge, olay bazlı Monte Carlo (fotoelektrik, Compton [LOD-0 Klein-Nishina örnekleyici], Rayleigh [LOD-0 Molière örnekleyici], çift oluşumu; NIST XCOM Ge tabloları `library/semiconductors/hpge`; uç plaka Al için LOD-0 shielding XCOM tablosu).
Bir olaydaki tüm gamaların tamamen etkin hacimde bıraktığı enerji toplanır (gerçek tesadüf toplamı). Ölü katman tamamen ölü; elektron yerel; K-flüoresan kaçışı, X-ışınları, iç dönüşüm elektronları, açısal korelasyon yok (sınırlama).
Kaynak yüzü düz n+ yüzü, oluk uzak (p+) yüzde (varsayım).

**Doğrulama kapıları (veriye bağlı değil, koşudan önce):** (i) enerji korunumu (etkin + ölü + kaçan = yayılan), (ii) tek gama sınırında Ge ve Al için bilinen Beer-Lambert toplam zayıflaması, (iii) kaskad kapalıyken her çizginin verimi tek hat verimine eşit (istatistik sınırı içinde). Biri geçmezse CV1-A **DEĞERLENDİRİLMEDİ** olur, sayımlar okunmaz.

**Net alan tahmincisi (A1/A2'nin pencere tanımının uygulanışı, veri ve model için AYNI):** çizgi enerjisini içeren bin = k; tepe penceresi = bin k−2…k+2 (5 bin); yan bantlar = k−4…k−3 ve k+3…k+4.
Veri: önce her binde `D_i = S_i − 0,3208·B_i` (0,3208 = 61 200/190 800); yan bant yoğunlukları (sayım/keV, genişlik ağırlıklı) yan bant merkez enerjilerinde doğrusal ara/dış değerlenir, tepe binlerinde bin merkezinde integre edilip `ΣD` penceresinden çıkarılır.
Belirsizlik: Poisson, doğrusal katsayılarla yayılım (S ve 0,3208²·B). Arka plan çıkarımı = `0,3208·Σ_pencere B_i + taban çizgisi integrali`; dışlama: göreli belirsizlik > %20 ya da çıkarım > net·%30 ya da net ≤ 0.
Model: aynı tahminci, bozunma başına beklenen olay sayısına (arka plan koşusu yok) uygulanır; böylece 238,6 penceresindeki Ra-224 ve 860,6 penceresindeki 277,37+583,19 toplam tepesi modelde kendiliğinden bulunur. `R_model(E) = N_net,model(E)/I_γ(E)`; ε_model(E) aynı büyüklüktür (bozunma başına, I_γ'ye bölünmüş). I_γ(238,6)=0,436 (yalnız Pb-212; ölçülen R(238,6) ile aynı tanım), Tl-208 çizgileri için 0,3594·I.
**Karar kuralı:** merkez değerlerle A1 ve A2 ayrı ayrı PASS/FAIL; tarama aralığı (plaka, aralık, n+ derinliği, dal) raporlanır, tek en iyi değer seçilmez. 238,6 referans piki dışlanırsa A1 DEĞERLENDİRİLMEDİ; dışlanan diğer pikler raporlanır ve kalanlarla karar verilir; dört pikten üçü dışlanırsa A1 DEĞERLENDİRİLMEDİ (ön kayıtta olduğu gibi). `counts_before_qc` yalnız duyarlılık.
**Tek koşu:** `python validation/run_measured_r3.py`; FAIL ise hiçbir parametre, pencere veya eşik değiştirilmez.
**Uygulama ayrıntıları (koşudan ve sayım okumadan önce eklendi):** A2'de de dört pikten üçü ya da fazlası dışlanırsa A2 DEĞERLENDİRİLMEDİ; aksi halde dışlanmayan tüm piklerle karar verilir. Genel durum: A1 ya da A2 FAIL ise FAIL; ikisi PASS ise PASS; aksi halde NOT_EVALUATED.
Model koşusu: olay çıktısı başına 5×10^7 olay, tohum 20261224; tarama = merkez + tek tek (plaka 1 ve 3 mm, aralık 3 ve 10 mm, n+ derinliği 0,89 ve 1,19 mm, Tl-208 dalı 0,3584 ve 0,3604). Model koşusu yalnız `--with-data` ile sayım sütunlarını okur; doğrulama kapıları (`cargo test -p df-engine-lod0 --lib hpge_cascade`) `validation/cv4_hpge_entry.py` içinde sayımlardan önce çalışır.

---

## EK TM.17 — Geant4 RealSurface 2.2 DAVIS LUT + birincil kaynaklı girdilerle POST-HOC sınama (2026-12-29, koşudan ÖNCE yazıldı)

**POST-HOC (doğrulama değildir):** `KS.1`, `KS.4` ve `KS.6` mühürleri açıktır; `TM.12`–`TM.16` sonuçları bu ek yazılırken biliniyordu. Bu ek yukarıdaki satırları değiştirmez, üç kör sınamayı (`KS.1`, `KS.4`, `KS.6`) `FAIL` durumunda bırakır ve kütüphane kaynaklarına (`crates/df-optics/src`, `crates/df-engine-lod0/src`) bu aşamada (`TM.17a`) dokunmaz. Kilit dosya: `validation/tm17/criteria_tm17.json`.

- **Kümülâtif çoklu sınama uyarısı:** `TM.12` (11) + `TM.13` (11) + `TM.14` (15) + `TM.15/16` (12) + `TM.17` (4) = **53 aday** (ön kayıtlı `TM.14`–`TM.17`: 31 aday). `KS.6` denetim kümesi `TM.14` ve `TM.15/16`'dan sonra üçüncü kez kullanılmaktadır; gerçek kör denetim değildir. Herhangi bir model değişikliği yalnızca daha önce görülmemiş **dördüncü kör sınama** ile doğrulanabilir.
- **Resmi DAVIS LUT veri kaynağı:** Geant4 v11.2.2 `RealSurface 2.2` (`data/RealSurface2.2/`, `https://cern.ch/geant4-data/datasets/G4RealSurface.2.2.tar.gz`, MD5 `ea8f1cfa8d8aafd64b71fb30b3e8a6d9`, SHA-256 `9954dee0012f5331267f783690e912e72db5bf52ea9babecd12ea22282176820`, Geant4 Software License). `PolishedTeflon` ve `RoughTeflon` LUT'ları (`*_LUTR.z` + `*_LUT.z`) doğrudan `SurfaceFinish::RealSurfaceDavis` ile okunur; veri yoksa açık hata (`Err`) döner, analitik tabloya sessiz geri dönüş YAPILMAZ. Serbest `sigma_alpha` parametresi yoktur.
- **Bağımsız optik doğrulama (CTR'den bağımsız, ayar yok):** `TM.12` (`validation/tm12/inputs_tm12.json`) 3 / 5 / 10 / 20 mm LSO (`2×2 mm²` kesit, Teflon sarım, `n_grease = 1,41`) LTE kıyaslaması (`0,682 / 0,617 / 0,497 / 0,386`, sınır `|rel_dev| ≤ %8`) hem `PolishedTeflon` hem `RoughTeflon` için hesaplanır; bilgi amaçlı Meltmount `n = 1,582` LTE ve `KS.1` `L1–L3` (`n = 1,582 / 1,42 / 1,0`) değerleri de raporlanır. Yalnız doğrulama ve bilgidir; CTR'ye göre ayar yapılmaz.
- **Seçim / denetim ayrımı ve sınırlar (`validation/tm15/criteria_tm15.json` ile BİREBİR AYNI, gevşetme yok):**
  - Seçim = `KS.1` (11 nokta) + `KS.4` (3 nokta) = 14 nokta (`select` adımı `KS.6` ölçümünü okumaz); Denetim = `KS.6` (10 nokta, seçimi değiştirmez).
  - `S1`: 12 kısa seçim noktasında ortanca `|sapma| ≤ %10` VE en büyük `|sapma| ≤ %20`.
  - `S2`: `P11` ve `S3` `|sapma| ≤ %10`.
  - `S3`: `P11/P10` ve `S3/S2` boy oranları sapması `≤ %15`.
  - `S4`: 14 noktada ortanca `|sapma|` tabandan küçük.
  - `A1`: 10 `KS.6` noktasında ortanca `|sapma|` tabandan küçük.
  - `A2`: en büyük `|sapma|` tabandan büyük değil.
  - `A3`: 20 mm / 3 mm oranı `%15` içinde olan SiPM sayısı tabandan az değil VE ortanca oran sapması tabandan küçük.
- **Sıralı 4 aday:**
  1. `davis_polished_teflon_only` (`sourced: true`): `RealSurfaceDavis("PolishedTeflon")`, pencere yok, `P_CT = 0`.
  2. `davis_rough_teflon_only` (`sourced: true`): `RealSurfaceDavis("RoughTeflon")`, pencere yok, `P_CT = 0`.
  3. `davis_polished_plus_sourced_ct` (`sourced: true`): `RealSurfaceDavis("PolishedTeflon")` + `TM.15` birincil kaynaklı girdileri (`lyso_two_rise`, `cherenkov_fluct30`, `chain_ks1_20gs` ve Gauss uydurma, `resin_index_p7`) + yalnız birincil kaynaklı `P_CT` (`S1–S3` Broadcom NUV-MT @ 15,5 V OV `%33,8`; kaynaksız cihazlarda `P_CT = 0`), pencere yok.
  4. `davis_polished_plus_window_ct_diag` (`sourced: false / TANI`): `RealSurfaceDavis("PolishedTeflon")` + üretici `n` değerli pencere (`0,20 mm` `VARSAYIM`; `0,10 mm` ve `0,40 mm` duyarlılık bandı; S13360-CS `n = 1,41`, S14160 `n = 1,57`, KETEK PM3325/3350 `n = 1,54` `VARSAYIM`, SensL FJ30035 `n = 1,53`, Broadcom `n = 1,52` `VARSAYIM`, FBK reçineli `P7` `n = 1,42`, `KS.4`/`KS.6` `n = 1,52` `VARSAYIM`, bare `P8–P11` penceresiz) + birincil/düşük-`V_OV` `P_CT` (`S1–S3` `%33,8`, `P1` `%6`, `P7–P11`/`E3`/`E20` `%23`, kaynaksız cihazlarda `0`) + `TM.15` birincil girdileri. `TM.15` Aday 11'in serbest `sigma_alpha` olmadan Geant4 DAVIS karşılığıdır; `sourced: false` olduğu için ÖNERİLEMEZ.
- **Karar kuralı:** Öneri (`validation/tm17/oneri_tm17.json`, `TM.17b` aşamasında) yalnızca `sourced: true` olan bir aday `S1–S4` ve `A1–A3` ölçütlerinin tamamını birlikte geçerse yazılır; aksi halde karar `BULUNAMADI` olarak raporlanır.
- **Koşular:** `cargo run --release -p df-optics --example tm17_lce` (`100_000` foton/dilim, `target/tm17/` + `validation/tm17/optics_summary_tm17.json`) ve `cargo run --release -p df-engine-lod0 --example tm17_ctr -- all` (`validation/tm17/results_tm17.json`).

---

## EK KS.9 — DÖRDÜNCÜ KÖR SINAMA, adım 1: öngörüyü kilitle (2026-12-29, koşudan ÖNCE yazıldı)

Bu ek yukarıdaki satırları değiştirmez. Eski `validation/ks1`, `ks4`, `ks6`, `ks8`, `tm3`–`tm19` dosyalarına dokunulmaz. Kilit dosya: `validation/ks9/criteria_ks9.json`.

- **Kör durum ve mühür:** Ölçülen CTR değerleri verilmemiştir, diskte/web'de aranmamıştır, hafızadan sayı yazılmamıştır; mühürlü cevap dosyasının SHA-256 özeti `712142cf53132f1f05bf13da02160454376c6ef30944f164bf54a0d24c912798`. Bu görevde hiçbir karşılaştırma yapılmaz ve `PASS`/`FAIL` yazılmaz; sonuç **`MÜHÜR AÇILMADI`** olarak kalır. Açık olan önceki kör sınamalar (`KS.1`, `KS.4`, `KS.6`) `FAIL` kalır.
- **Dondurulmuş çekirdek model:** `TM.18`/`TM.19` sonundaki çekirdek model (`commit 1718ab04f5c2`) OLDUĞU GİBİ dondurulur; `crates/df-optics/src/` ve `crates/df-engine-lod0/src/` kaynaklarına DOKUNULMAZ. Serbest CTR-ayarlı parametre yoktur.
- **Düzenek (mühürlü makale Tablo I, II, Böl. III–IV.A, Şek. 10 — CTR değerleri hariç):**
  - 8 kanallı `FastIC+` ASIC (65 nm CMOS, `12,5 mW/kanal`, dahili PLL-TDC: `1,28 GHz / 16 faz`, `TDC_LSB = 24,4 ps`, `σ_TDC = 13,3 ps` → `FWHM_TDC = 31,3 ps`). İki özdeş dedektör karşı karşıya, `22Na` (`511 keV` fototepe), `~20 °C`, uçtan okuma.
  - Bütün kristaller en az 5 kat Teflon bant ile sarılı; kuplaj **Cargille Meltmount `n_D = 1,582`** (`588 nm`, `~25 °C`); SiPM çalışma aşırı gerilimi `V_OV = 10 V`.
- **Optik model seçimi (`TM.17` bağımsız LTE kuralı — CTR'ye bakılmadan):** `TM.17` bağımsız `3/5/10/20 mm` Gundacker 2013 LTE testinde `RealSurface 2.2 PolishedTeflon` `−%52,8 .. −%57,9` ile **FAIL** verirken, `TM.12` yayımlanmış `ContactWrap` modeli (`R = 0,98`, `n = 1,37`, `σ_α = 0,5°`, `n_crystal = 1,82`, `L_abs = 300 mm`, `L_sc = 700 mm`, JINST 8 P07014) aynı CTR'den bağımsız LTE sınamasında `−%1,9 .. −%7,1 ≤ %8` ile **PASS** vermiştir. Bu nedenle `KS.9` ana öngörüsünde `TM.12` `ContactWrap` + `Merzi 2023` (JINST 18 P05040) **`200 µm` cam pencere (`SensorWindow::new`, `n = 1,52`)** kullanılır.
- **Zamanlama bütçesi, çift sayım koruması, `P_CT` ve `TM.19` Cherenkov:**
  - Lider kenar akım karşılaştırıcısı, tek-SPAD düzeyinden başlayan düşük eşik taraması (`[0,3; 0,5; 1,0; 1,5; 2,0; 3,0; 4,0; 6,0; 8,0; 12,0; 16,0; 24,0; 32,0] spe`) ile bağımsız seçim/değerlendirme kümelerinde en iyi eşik seçilir.
  - **Çift sayım koruması:** Şekil 10'daki `FWHM_PJ` (`85 ± 2 ps` 3×3 / `145 ± 3 ps` 4×4, `16 V` OV lazer taraması) içsel SPTR + tek-foton elektronik titreşim bileşimi olduğundan `run_timing_sensor_scan` içine `sptr_fwhm_ps` olarak verilir ve fazladan elektronik gürültü iki kez sayılmaz (`noise_rms_mv = 0`). Sabit sistem tabanı (`FWHM_laser = 28 ps` çıkarılarak `FWHM_syst_gamma = sqrt(max(0, FWHM_syst² − 28²))`: tek dedektör `32,63 ps` 3×3, `49,65 ps` 4×4; iki dedektör karesel `√2 · FWHM_syst_gamma` = `46,15 ps` 3×3, `70,21 ps` 4×4) benzetilmiş CTR'ye karesel (`hypot`) eklenir. `10 V` vs `16 V` OV farkı `FWHM_PJ` belirsizliğine konur.
  - **Çapraz konuşma (`Merzi 2023`):** `AvalancheNoise::from_prompt_crosstalk_prob(P_CT, 0, 0)` ile paketli `10 V` OV doğrudan optik çapraz konuşması (`3×3 / 50 µm`: merkez `0,235` [`0,22–0,25`]; `4×4 / 40 µm`: merkez `0,185` [`0,17–0,20`]; `AP/DeCT < %1` → `0`).
  - **Cherenkov (`TM.19`):** `df_optics::cherenkov::CherenkovRadiator::lyso()` ilk-ilkeler Frank–Tamm CSDA verimi (`390–750 nm`, sıfır ayar) ve NUV-MT tayf ağırlıklı PDE üzerinden `ArrivalMix` `prompt_frac` ile dahildir; Cherenkov kapalı duyarlılık yalnız bilgi alanı (`ctr_fwhm_ps_cherenkov_off_info`) olarak raporlanır.
- **Kristal ve SiPM girdileri (Tablo I, II ve Merzi 2023; eksik/varsayım alanları açıkça etiketli):**
  - `Fast-LGSO:Ce (Oxide)`: `τ_d = 33 ns`, `ILY = %90 NaI:Tl` → merkez `36 000 ph/MeV` (`34–38 ph/keV`, `NaI:Tl 38–40` kabulü `VARSAYIM`, `±%10`), `τ_r = 14,5 ps` (`[9, 20] ps` literatür aralığı), `μ = 0,78 cm⁻¹` (`KS.4` PMC4747834); optik `n/L_abs/L_sc` ve Cherenkov radyatörü LYSO ile aynı (`VARSAYIM`).
  - `LYSO:Ce,Ca (CPI)`: `τ_d = 40 ns`, `ILY = 45 000 ph/MeV` (`±%10`), `τ_r = 25,0 ps` (`[10, 40] ps` literatür aralığı `VARSAYIM`), `μ = 0,81863 cm⁻¹` (NIST XCOM).
  - `LYSO:Ce,Ca (TAC)`: `τ_d = 35 ns`, `ILY = 30 000 ph/MeV` (Tablo I merkez; `±%12,5` belirsizlik, Nadig 2023 `34,5–40` notuyla), `τ_r = 22,5 ps` (`[10, 35] ps` `VARSAYIM`), `μ = 0,81863 cm⁻¹`.
  - `LYSO:Ce (Saint-Gobain)`: `τ_d = 36 ns`, `ILY = 33 200 ph/MeV` (`±%10`), `τ_r = 68,0 ps` (`[60, 75] ps`, KS.1/Gundacker 2020 birincil), `μ = 0,81863 cm⁻¹`.
  - `FBK NUV-HD-MT LFv2 M0 3×3 (50 µm)`: `PDE(420 nm) = 0,64` (`0,63–0,65`, `±%5` göreli; LYSO yayım ve Cherenkov tayflarıyla ağırlıklı), `P_CT = 0,235`, `FWHM_PJ = 85 ps`, `FWHM_syst = 43 ps`, `200 µm` cam pencere (`n = 1,52`).
  - `FBK NUV-HD-MT LF M0 4×4 (40 µm)`: `PDE(420 nm) = 0,615` (`0,60–0,63`, `±%5` göreli), `P_CT = 0,185`, `FWHM_PJ = 145 ps`, `FWHM_syst = 57 ps`, `200 µm` cam pencere (`n = 1,52`).
  - `HPK S13360-3050VE 3×3 (50 µm)` (**ikincil / `girdi eksik`, `M5`**): Şekil 10'da `FastIC+` `FWHM_PJ`/`FWHM_syst` verilmediğinden `K1–K4` ölçütlerine GİRMEZ; `KS.1` `P1` SPTR (`135 ps`) ve `3×3` taban (`43 ps`) `VARSAYIM` vekilleriyle geniş belirsizlik altında bilgi amaçlı raporlanır.
- **9 nokta (8 ana + 1 ikincil):**
  - Ana: `M1` (Fast-LGSO `2×2×3`, FBK 3×3), `M2` (LYSO CPI `2×2×3`, FBK 3×3), `M3` (LYSO TAC `2×2×3`, FBK 3×3), `M4` (LYSO TAC `2×2×3`, FBK 4×4), `M6` (LYSO TAC `2,8×2,8×20`, FBK 4×4), `M7` (LYSO TAC `3×3×20`, FBK 4×4), `M8` (LYSO SG `3×3×20`, FBK 4×4), `M9` (LYSO CPI `3,12×3,12×20`, FBK 4×4).
  - İkincil (`girdi eksik`, ölçüt dışı): `M5` (LYSO TAC `2×2×3`, HPK S13360-3050VE 3×3).
- **Kilitli geçme ölçütleri (`K1–K4`, gevşetme yok):**
  - **`K1`:** 8 ana noktada (`M1–M4`, `M6–M9`) ortanca `|merkez − ölçülen| / ölçülen ≤ %15` VE hiçbiri `%25`'i aşmaz.
  - **`K2`:** 8 ana nokta üzerinde merkez ile ölçülenin Spearman sıra korelasyonu `≥ 0,80` (küme içi `3 mm` ve `20 mm` Spearman ayrıca raporlanır, ölçüte girmez).
  - **`K3`:** Boy ve alan ölçekleme oranları (`M6/M4`, `M7/M4`, `M4/M3`) ölçülen orandan en çok `%15` sapar.
  - **`K4`:** `%95` aralıkları 8 ana noktanın en az 6'sını kapsar VE `%68` aralığın yarı genişliği hiçbir ana noktada merkezin `%20`'sini aşmaz.
  - **Genel sonuç:** `K1`, `K2`, `K3` ve `K4` birlikte `PASS` ise `PASS`, aksi hâlde `FAIL`. `M5` ikincildir, hiçbir ölçüte girmez. `FAIL` çıkarsa model, girdi, aralık ve ölçüt değiştirilmez.
- **Koşular (`Verify` / `run_tm_stage.py --stage ks9`):** `cargo run --release -p df-optics --example ks9_lce` (`target/ks9/` + `validation/ks9/optics_summary_ks9.json`) ve `cargo run --release -p df-engine-lod0 --example ks9_ctr` (`validation/ks9/predictions_ks9.json`).


