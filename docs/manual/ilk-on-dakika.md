# İlk On Dakika Kılavuzu (DetForge Studio)

> **English guide:** [`docs/manual/en/first-ten-minutes.md`](en/first-ten-minutes.md)
> **Doğrulama notu:** Bu kılavuzdaki tüm HTTP uçları, komutlar ve JSON alan adları sunucu entegrasyon testiyle (`crates/df-server/src/first_ten_minutes_tests.rs`) doğrulanır. Buradaki LOD-0 çalıştırması hızlı analitik/Monte Carlo yaklaşımıdır; çalışma süresi donanım ve olay sayısına bağlıdır. Dış laboratuvar doğrulaması sürmektedir (bkz. `docs/VALIDATION.md`); bu kılavuzda doğrulanmamış başarım iddiası yer almaz.

Bu kılavuz yeni bir kullanıcının DetForge Studio ile ilk uçtan uca akışını 6 adımda anlatır:
1. Örnek projeyi açma ve doğrulama,
2. Çalışmayı çalıştırma ve arşivleme,
3. Açıkça **sentetik** etiketli örnek ölçüm dosyasını yükleme,
4. Ölçümü arşivlenmiş simülasyonla karşılaştırma,
5. Belirsizlik bütçesini okuma,
6. Karşılaştırma ve koşu raporlarını dışa aktarma.

---

## Başlatma (Sunucu veya CLI)

Projeyi derledikten sonra yerel web çalışma ortamını başlatın (yalnız `127.0.0.1` arayüzüne bağlanır):

```bash
./target/release/df-server --port 7878
# Alternatif (tarayıcıyı kendiliğinden açar; kapatmak için --no-open):
./target/release/df-studio serve --port 7878
```

Tarayıcıda `http://127.0.0.1:7878` adresini açın. Sunucunun hazır olduğunu doğrulamak için:

- `GET /api/health` → `{"ok": true, ...}`

Komut satırından (CLI) aynı örnek projeyi doğrulamak, arşivli çalıştırmak ve raporlamak için:

```bash
./target/release/df-studio validate examples/lyso_sipm_tia.dfproj.json
./target/release/df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive
./target/release/df-studio report <run_id>
./target/release/df-studio export <run_id>
```

---

## Adım 1 — Örnek Projeyi Açın

- **Arayüz:** Üst çubuktaki **Proje** menüsünden `examples/lyso_sipm_tia.dfproj.json` dosyasını seçin (veya **Galeri** listesinden `LYSO + SiPM + TIA (511 keV gama)` örneğini açın). Bu proje 3×3×20 mm `LYSO:Ce` kristali, `Hamamatsu S14160-3015PS` SiPM (`V_bias = 42.0 V`, `T_op = 298.15 K` = `25.0 °C`) ve hızlı TIA (`R_f = 330 Ohm`, `BW_tia = 150 MHz`) zincirini 5000 olayla tanımlar.
- **Sunucu API:**
  - `GET /api/examples` → örnek proje listesinde `lyso_sipm_tia.dfproj.json` görünür.
  - `POST /api/load-project` → gövde `{"path": "examples/lyso_sipm_tia.dfproj.json"}`, yanıt `project` nesnesini döner.
  - `POST /api/validate` → proje JSON'unu doğrular ve `ok: true` ile çözülmüş `resolved_parameters` haritasını (`E_gamma`, `L_scint`, `V_bias`, `R_f`, `BW_tia`, `T_op`) döner.

---

## Adım 2 — Çalışmayı Çalıştırın

- **Arayüz:** Üst araç çubuğunda **⚙ Motorlar ▾** menüsünden **Doğruluk: LOD-0 (Hızlı Rust MC)** ve **SPICE: Davranışsal (LOD-0)** seçeneklerini bırakıp **▶ Çalışmayı Hesapla** düğmesine basın. İş bitince **3B Geometri & İzler** ve **MCA Spektroskopi** sekmelerini inceleyin.
- **Sunucu API:**
  - `POST /api/run?lod=0&spice=behavioral` (gövde: proje JSON'u) → HTTP `202` ve `job_id` döner.
  - `GET /api/job/{id}` → `status` alanı `"done"` olana kadar yoklanır.
  - Biten işin `result` nesnesinde şunlar bulunur:
    - `run_id`: `runs/<run_id>/` arşiv kimliği (ayrıca `GET /api/runs` listesinde görünür),
    - `report.analysis.mca.fit`: fotopik konumu `mean_mv`, enerji çözünürlüğü `resolution_pct`, pik bölgesi sayımı `peak_region_counts`,
    - `report.analysis`: ortalama yük `mean_charge_pc`, taban gürültüsü `baseline_noise_rms_mv`,
    - `report.sensor_operating_point`: etkin sensör çalışma noktası (kazanç `gain` vb.).

---

## Adım 3 — Örnek Ölçüm Dosyasını Yükleyin (Sentetik Etiketli)

> **ÖNEMLİ — SENTETİK ÖRNEK VERİ:** Depodaki `examples/user_measurement/synthetic_cs137.csv` dosyası **gerçek bir ölçüm değildir**; yalnızca yazılım akışını denemek için üretilmiş sentetik bir Cs-137 (662 keV) spektrumudur. Dosyanın ilk satırında açıkça şu etiket bulunur:
> `# SYNTHETIC EXAMPLE - NOT A MEASUREMENT (olcum degil)`
> DetForge bu etiketi otomatik tanır, tüm raporlara `ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data` bandını basar ve sentetik dosyalara hiçbir zaman `"bağımsız sınama"` etiketi vermez.

- **Arayüz:** **Kalibrasyon (EC)** sekmesine geçin → **Ölçümümü karşılaştır** kartında **📂 Ölçüm Dosyası Yükle** düğmesine basıp `examples/user_measurement/synthetic_cs137.csv` dosyasını (veya kendi laboratuvar `.csv`, `.mca`, `.json`, `.n42`, `.chn` dosyanızı) seçin. Desteklenen/desteklenmeyen dosya türlerinin tam tablosu `GET /api/file-types` ucundan (ve [`dosya-turleri.md`](dosya-turleri.md) belgesinden) okunur.
- **Kurulum kapısı (salt-okunur kontrol):** `POST /api/user-compare` ucuna `run_id: ""` ile `file_name`, `content`, `setup` (`crystal`, `sensor`, `bias_v`, `temperature_c`, isteğe bağlı `electronics`) ve `dataset_role` gönderildiğinde sunucu diske hiçbir şey yazmadan `gate` (`gate.open`) ve `synthetic` durumunu denetler.

---

## Adım 4 — Ölçümü Simülasyonla Karşılaştırın

> **Fiziksel not:** Adım 1'deki varsayılan `lyso_sipm_tia.dfproj.json` projesi 511 keV gama, `synthetic_cs137.csv` ise sentetik 662 keV spektrumudur. Bu kılavuzda `align_photopeak: true` seçeneği yalnızca eksen hizalama ve karşılaştırma boru hattını göstermek için kullanılır; gerçek fiziksel doğrulama değildir. 662 keV Cs-137 örneği için depoda `examples/nai_tl_cs137.dfproj.json` projesi de bulunur.

- **Arayüz:** **Ölçümümü karşılaştır** kartında:
  1. **Simülasyon Koşusu** listesinden Adım 2'de oluşan `run_id`'yi seçin.
  2. Zorunlu 4 kurulum alanını doldurun: **Kristal** (`crystal`: `LYSO 3x3x20 mm`), **Sensör** (`sensor`: `Hamamatsu S14160-3015PS`), **Gerilim [V]** (`bias_v`: `42.0`), **Sıcaklık [°C]** (`temperature_c`: `25.0`) ve isteğe bağlı **Elektronik** (`electronics`: `Fast TIA`).
  3. **Veri Rolü** (`dataset_role`: `sınama` veya `ayar`), **Çalışma ID** (`study_id`), **Normalizasyon** (`normalization`: `area`) ve **Fotopik hizala** (`align_photopeak`) seçeneklerini ayarlayın.
  4. **▶ Ölçümümü Karşılaştır** düğmesine basın.
- **Sunucu API (`POST /api/user-compare`):**
  ```json
  {
    "file_name": "synthetic_cs137.csv",
    "content": "# SYNTHETIC EXAMPLE - NOT A MEASUREMENT (olcum degil)\nenergy [keV],counts\n...",
    "setup": {
      "crystal": "LYSO 3x3x20 mm",
      "sensor": "Hamamatsu S14160-3015PS",
      "bias_v": 42.0,
      "temperature_c": 25.0,
      "electronics": "Fast TIA"
    },
    "run_id": "<Adım 2 run_id>",
    "normalization": "area",
    "align_photopeak": true,
    "dataset_role": "sınama",
    "study_id": "first_10_min"
  }
  ```
  (Gruplanmış simülasyon veya dalga formu karşılaştırması için benzer biçimde `POST /api/exp-compare` kullanılır.)
- **Yanıtta okunacak temel alanlar:**
  - `gate.open` (`true`), `synthetic` (`true`), `label` (`ÖLÇÜM DEĞİL / NOT A MEASUREMENT — synthetic example data`),
  - `independent_validation` (`false`), `validation_label` (`null`), `leakage_detected`,
  - `comparison.chi2_ndf`, `comparison.ks_d`, `comparison.ks_p`,
  - `comparison.d_position`, `comparison.d_fwhm`, `comparison.d_resolution_pp` (`Ölçüm − Sim` işaret kuralı),
  - `comparison_report` (`schema: "detforge.comparison.report/v1"`).

Ayrıntılı formüller ve sınırlar için bkz. [`olcum-karsilastirma.md`](olcum-karsilastirma.md).

---

## Adım 5 — Belirsizlik Bütçesini Okuyun

- **Arayüz:**
  - Hızlı özet için **MCA Spektroskopi** sekmesindeki **Belirsizlik Bütçesi (Enerji FWHM)** şeridine bakın.
  - Düzenlenebilir tam bütçe için **Optimizasyon & UQ** sekmesine geçin, **Belirsizlik Bütçesi** kartında **⇄ Aktif Çalışmadan Al** düğmesine basın, parametre dağılımlarını (`normal`, `uniform`, `triangular`) ve kaynak etiketlerini (`veri sayfası`/`datasheet`, `kullanıcı`/`user`, `varsayım`/`assumption`) denetleyip **▶ Belirsizlik Bütçesi Hesapla** düğmesine tıklayın.
- **Sunucu API (`POST /api/uncertainty-budget`):**
  Adım 2'den gelen değerlerle Knoll çözünürlük bütçesi ileri modeli (`model: "resolution_budget"`) çalıştırılır:
  ```json
  {
    "observable": "energy_fwhm",
    "model": "resolution_budget",
    "sampling": "sobol",
    "n_samples": 1024,
    "seed": 2026,
    "rho": 0.0,
    "statistical_counts": 3800,
    "resolution_budget": {
      "total_resolution_pct": 8.8,
      "photopeak_mv": 850.0,
      "baseline_noise_rms_mv": 0.04,
      "mean_charge_pc": 83.0,
      "sensor_gain": 360000.0,
      "excess_noise_factor": 1.05
    },
    "parameters": [
      { "name": "sensor_gain", "nominal": 360000.0, "sigma": 18000.0, "distribution": "normal", "source": "datasheet" },
      { "name": "mean_charge_pc", "unit": "pC", "nominal": 83.0, "half_width": 2.5, "distribution": "uniform", "source": "user" },
      { "name": "excess_noise_factor", "nominal": 1.05, "half_width": 0.05, "distribution": "triangular" }
    ]
  }
  ```
- **Yanıtta okunacak temel alanlar:**
  - Toplam belirsizlik ve aralıklar: `total_sigma`, `ci68`, `ci95`,
  - Sobol duyarlılık sıralaması (`parameters[]` dizisi en büyük `sobol_total` katkısından aza sıralıdır): `sobol_first`, `sobol_total`, `share_of_total_pct`, `dominant_contributor`,
  - Kaynak denetimi ve fiziksel sınırlar: `source` alanı boş bırakılan `excess_noise_factor` otomatik olarak `"varsayım"` (`"assumption"`) etiketi alır (`source_was_assumed: true`); özet sayaçlar `assumption_count` ve `unspecified_source_count` alanlarında raporlanır. `excess_noise_factor >= 1` fiziksel alt sınırını korumak için örnekte sınırlı `"triangular"` dağılımı (`[1.00, 1.10]`) kullanılır; sınırsız bir dağılım (ör. geniş `"normal"`) fiziksel alt sınırın altına taşarsa sunucu o örnekleri alt sınıra kırpar ve bunu `warnings` dizisinde açıkça bildirir.

Ayrıntılar için bkz. [`belirsizlik-butcesi.md`](belirsizlik-butcesi.md).

---

## Adım 6 — Raporları Dışa Aktarın

DetForge iki tamamlayıcı rapor çıktısı üretir:

1. **Karşılaştırma Raporu (JSON ve betiksiz HTML):**
   - **Arayüz:** **Ölçümümü karşılaştır** kartındaki **⬇ Rapor JSON** veya **⬇ Rapor HTML** düğmelerine tıklayın.
   - **Sunucu API (`POST /api/comparison-report`):**
     - `{"format": "json", "report": <comparison_report>}` → `detforge.comparison.report/v1` şemasında biçimlendirilmiş JSON (SHA-256 dosya özetleri, `synthetic`, `metrics`, `warnings` dahil).
     - `{"format": "html", "report": <comparison_report>}` → `<script>` etiketi içermeyen, gömülü SVG grafikli tek dosya XSS-güvenli HTML.
2. **Arşivlenmiş Simülasyon Koşu Raporu ve ZIP Paketi:**
   - **Arayüz:** **Analiz** sekmesinde ilgili `run_id`'yi seçip **⬇ Rapor**, **⬇ Grafik** veya **⬇ Koşu verisi** düğmelerine tıklayın.
   - **CLI:** `df-studio report <run_id>` ve `df-studio export <run_id>`.
   - **Sunucu API:**
     - `GET /api/run/{id}/report` → JSON (`provenance.seed`, `provenance.project_sha256`, `provenance.project_hash_ok`, `markdown`, `has_png`),
     - `GET /api/run/{id}/report.md` → indirilebilir Markdown raporu,
     - `GET /api/run/{id}/report.png` → MCA spektrum grafiği (PNG),
     - `GET /api/run/{id}/export.zip` → tüm koşu dosyaları + rapor + grafik içeren ZIP arşivi.

---

## Sık Yapılan Beş Hata ve Çözümü

| # | Sık Yapılan Hata | Belirti / Sunucu Yanıtı | Çözüm |
|---|---|---|---|
| **1** | **Kurulum kapısı alanlarını eksik bırakmak veya sıcaklığı Kelvin girmek** | `POST /api/user-compare` yanıtında `gate.open: false`, `comparison: null` döner; `gate.reasons` eksik alanları (`setup.sensor` vb.) veya geçersiz `setup.temperature_c` değerini (ör. `298.15` K) listeler ve diske rapor yazılmaz. | 4 zorunlu alanın tamamını doldurun: `crystal` (çıplak sensör için `"none"`), `sensor`, `bias_v > 0` (Volt) ve `temperature_c ∈ [-273.15, 200]` (°C — Kelvin değerinden `273.15` çıkarın). |
| **2** | **Desteklenmeyen dosya türü yüklemek (`.gdml`, `.step`, `.xls`, `.kicad_mod`) veya bozuk/kısa CSV vermek** | `POST /api/upload-file` desteklenmeyen uzantıyı HTTP `400` (`Desteklenmeyen dosya türü`) ile reddeder ve dosyayı kaydetmez; `POST /api/user-compare` bilinmeyen uzantıda veya 10 satırdan az / düzensiz aralıklı CSV'de HTTP `400` döner. | `GET /api/file-types` veya [`dosya-turleri.md`](dosya-turleri.md) tablosunu kontrol edin. Tabloları `.xlsx` veya başlık satırlı, eşit aralıklı, en az 10 satırlı `.csv` biçimine (`energy [keV],counts`); CAD modellerini `.stl` biçimine dönüştürün. |
| **3** | **Aynı ölçüm dosyasını hem `ayar` hem `sınama` olarak kullanmak (veya sentetik dosyadan bağımsız sınama beklemek)** | Dosya adı değişse bile aynı bayt SHA-256 özeti hem `ayar` hem `sınama` rolünde kullanıldığında `leakage_detected: true`, `independent_validation: false`, `validation_label: null` olur ve `warnings` dizisine uyarı eklenir. Sentetik dosyalar da asla `"bağımsız sınama"` almaz. | Kalibrasyon (`ayar`) ve doğrulama (`sınama`) için fiziksel olarak ayrı ölçüm dosyaları kullanın; uyarıyı susturmak için `calibration/results/dataset_split_ledger.jsonl` defterini silmeyin; doğrulamada gerçek laboratuvar verisi kullanın. |
| **4** | **Belirsizlik bütçesinde `source` alanını boş bırakmak, ikinin kuvveti olmayan `n_samples` veya fizik dışı sayı girmek** | Kaynağı belirtilmeyen girdiler otomatik `"varsayım"` (`source_was_assumed: true`, `unspecified_source_count > 0`) olur; `sampling: "sobol"` iken ikinin kuvveti olmayan `n_samples` (ör. `500`) `warnings` uyarısı üretir; negatif/fizik dışı değer (ör. `total_resolution_pct: -5`) HTTP `400` ile reddedilir. | Doğrulanmış her girdi için `source` alanını `"datasheet"` (`"veri sayfası"`) veya `"user"` (`"kullanıcı"`) olarak etiketleyin; Sobol için ikinin kuvveti (`1024`, `2048`, `4096`) seçin; tüm fiziksel büyüklükleri geçerli pozitif aralıklarda girin. |
| **5** | **Geçersiz/olmayan `run_id` vermek veya sunucunun ürettiği `comparison_report` JSON'unu elle değiştirip dışa aktarmaya çalışmak** | `run_id` yol geçişi içeriyorsa (`../...`) HTTP `400`, arşivde yoksa HTTP `404` döner. `POST /api/comparison-report` ucuna metrikleri değiştirilmiş bir `report` gönderildiğinde sunucu bütünlük denetimi HTTP `400` (`unverified or modified comparison report`) döner. | Önce **Çalışmayı Hesapla** (`POST /api/run`) ile koşu üretip `GET /api/runs` içindeki geçerli `run_id` değerini (yalnız ASCII `[A-Za-z0-9_-]`) kullanın. Rapor metriklerini elle değiştirmeyin; açıklama eklemek için `POST /api/comparison-report` isteğinde `title`, `notes` veya ayrılmamış `extra_inputs` alanlarını kullanın. |
