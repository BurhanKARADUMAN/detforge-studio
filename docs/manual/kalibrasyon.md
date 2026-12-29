# Kalibrasyon (EC): açık ölçüm verisiyle model parametreleri

Bu bölüm `df-calib` açık veri kalibrasyon altyapısını, kapı kurallarını, 10 fit yöntemini, tek seferlik holdout doğrulamasını ve bilinen sınırları kapsar. Doğrulama ve kalibrasyon sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.

## Veri seti kütüphanesi

Her veri seti yerel bir `dataset.json` kaydıyla tanımlanır (açık veri setleri bu sürümde dağıtılmaz; bkz. `scripts/fetch_and_calibrate.py`). İndirilen dosyalar yerel önbellek dizinine gider (git'te yok sayılır).

| alan | anlamı |
|---|---|
| `id`, `number`, `title`, `authors`, `year`, `doi`, `url` | Kimlik ve atıf (her raporda DOI ile atıf) |
| `role` | `fit` · `holdout` · `qualitative` |
| `license` | `{id (SPDX), verified, source}`: lisans kayıt sayfasında okunduysa `verified: true` ve nerede okunduğu |
| `record_verified`, `verified_on` | Kayıt sayfası açılıp bilgiler oradan okundu mu |
| `files[]` | `{name, url, size_bytes, md5 (deponun yayımladığı), sha256 (ilk doğrulanmış indirmede sabitlenir), default}` |
| `setup` | Düzenek meta verisi: `crystal`, `sensor`, `bias`, `temperature`, `electronics` (+ isteğe bağlı diğerleri); her biri `{value, source, hint}` |
| `calibrates`, `notes` | Hangi parametreleri kısıtlar; doğrulama notları |

### Kapı (kodda zorlanır, `df_calib::Dataset::gate`)

Bir veri seti ancak şunların hepsi sağlanırsa fit'e girer:
- kayıt sayfası doğrulanmış,
- lisans doğrulanmış ve kabul edilen açık lisanslardan biri (CC0, CC-BY(-SA), ODC-BY, PDDL, MIT, Apache-2.0,
  BSD-3-Clause, GPL-3.0),
- `crystal`, `sensor`, `bias`, `temperature`, `electronics` alanlarının her biri bir kaynakla (`source`) verilmiş;
  yalnız dosya adından çıkarılan bilgi (`hint: true`) sayılmaz. Çıplak sensör ölçümünde `crystal` = "none" +
  kaynak,
- DOI var (açık veri) ya da set kendi ölçümümüz (`origin: "own"`): DOI gerekmez, lisans `own-unpublished`
  kabul edilir, ama ölçüm dosyası checksum ile dondurulmuş olmalı (`files[]` içinde MD5 ya da SHA-256).

Aksi halde durum `excluded`'dır ve `data list` nedenleri yazar. `qualitative` setler yalnız niteliksel
karşılaştırmada kullanılır.

### Holdout

`role: holdout` olan setler (#2 Hamburg ikinci set, #10 NaI saha) hiçbir fit'e verilemez:
`df_calib::FitInput::admit` hata döner. Yalnız `HoldoutInput::open` ile, son doğrulamada açılır.

### Komutlar

```bash
df-studio data list [--json]                          # durum, lisans, kapı nedenleri
df-studio data fetch <id> [--file <ad>]... [--max-gb 2]   # varsayılan dosyalar ya da adı verilenler
df-studio data verify <id> [--json]                   # önbellekteki ya da bağlı dosyaların MD5/SHA-256 kontrolü
df-studio data link <id> <dosya> <yerel_yol>          # elde olan bir kopyayı checksum kontrolüyle bağla (kopyalanmaz)
df-studio data path <id> <dosya>                      # dosyanın kullanılan yolu (önbellek ya da bağlantı)
```

`link`, dosyayı kaydedilmiş MD5/SHA-256 ile karşılaştırır; uyuşmazsa bağlamaz. Bağlantılar makineye özgüdür:
`calibration/cache/local_sources.json` (git'e girmez). Büyük arşivler yerinde kalır ve akışla okunur
(`tools/calib/extract.py`).

`fetch` `curl` ile `<ad>.part`'a indirir, deponun MD5'ini ve varsa sabitlenmiş SHA-256'yı kontrol eder,
uyuşmazsa dosyayı siler ve hata verir; uyuşursa yerine taşır. Toplam boyut `--max-gb` sınırını aşarsa indirme
başlamaz (Hamburg setlerinde tek dosya 2.6–15 GB).

## İçe aktarma ve ortak ölçüm modeli

Her içe aktarıcı `df_calib::measurement::Measurement` üretir:
- `Spectrum`: kanal başına sayım, kalibrasyon polinomu x(ch) = c0 + c1·ch + … (ch 0'dan başlar), eksen birimi
  (`channel`/`keV`/`mV`), canlı süre, meta veri.
- `Table`: adlandırılmış, birimli sütunlar (ör. DCR–T), boş/sayısal olmayan hücre = NaN.
- `Waveform`: zaman [ns] + değer + birim.

| biçim | işlev | notlar |
|---|---|---|
| NPES JSON v2 | `import::npes_json` | Her veri paketi: enerji spektrumu + varsa arka plan; `numberOfChannels` ile bin sayısı ve `polynomialOrder` ile katsayı sayısı tutarlı olmalı; `deviceData`/`sampleInfo`/zamanlar meta veriye |
| CSV/TSV/DAT | `import::csv_table` | `,` `;` sekme ya da boşluk ayraçlı; başlık `ad [birim]`/`ad (birim)`; başlıksız (tamamı sayısal ilk satır) dosyada sütunlar c1..cN; ondalık virgül kabul |
| xlsx | `import::xlsx_table` | İlk ya da adı verilen sayfa; paylaşılan/satır içi metin, eksik hücre NaN (Office Open XML, ek kütüphane yok) |
| HDF5 | `import::hdf5_tables` | WSL `detforge` ortamındaki h5py ile JSON'a çevrilir; sayısal veri kümeleri (değer sınırının altındakiler) tablolara |

Önizleme: `df-studio data import <dosya> [--json]`.

## Veri seti → proje eşlemesi

not included in the public release (see scripts/fetch_and_calibrate.py):

| alan | anlamı |
|---|---|
| `kind` | `spectrum_chain` (kaynak→kristal→sensör→elektronik), `sensor_bench` (çıplak sensör + ışık kaynağı; projenin yalnız sensör bloğu kullanılır), `timing` (CTR) |
| `template` | Şablon proje (repo köküne göre) |
| `set` | Noktalı yol → JSON değeri (`"sensor.component_id"`, `"parameters.V_bias.expr"`, `"study.timing.cfd_fraction"`); şablonda olmayan ara alan = hata (yazım hatası yakalanır) |
| `provenance` | Her değişikliğin hangi düzenek alanından geldiği |
| `missing_components` | Kütüphanede henüz olmayan bileşenler (`id`, neden) |

`df-studio data project <id> [-o x.dfproj.json]` projeyi üretir ve katalogla doğrular; eksik bileşen ya da
geçersiz alan varsa tüm nedenlerle hata verir (çıkış kodu 2). Kütüphaneye bileşen yalnız üretici veri sayfası
referansıyla (`datasheet_ref`) eklenir.

## Ölçüm–simülasyon karşılaştırması

> Web arayüzü (**Ölçümümü karşılaştır** kartı), tüm normalizasyon/belirsizlik formülleri, ayar/sınama SHA-256 sızıntı denetimi, JSON/HTML rapor dışa aktarımı ve güvenilmeyecek durumlar için bkz. [`olcum-karsilastirma.md`](olcum-karsilastirma.md).

```
df-studio data compare <id> --measurement <dosya> --run <run_id> [--spectrum <ad>] [--no-align] [-o <dizin>] [--final-holdout]
```

- Simülasyon: arşivlenmiş run'ın `events.csv` → `peak_mv` sütunu (olay başına darbe yüksekliği).
- Fotopik hizalama (varsayılan): iki spektrumun fotopikleri Gauss + doğrusal arka plan ile fit edilir, simüle eksen
  `ölçek = μ_ölçüm / μ_sim` ile ölçülen eksene taşınır (kazanç/kalibrasyon farkı ölçek faktöründe kalır).
  `--no-align`: eksenler aynı birimde kabul edilir, konum farkı raporlanır.
- Normalizasyon: pencere içi alan (varsayılan 0.05–1.3 × ölçülen fotopik).
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
  (D, p), bin başına pull.
- Çıktı (yerel rapor dizini (not included in the public release), gitignore): `report.md`, `comparison.json`, `overlay.csv`,
  `overlay.svg` (log ölçek), `residuals.svg`.
- Kapıdan geçmeyen setler raporda "Qualitative comparison only" olarak işaretlenir. Holdout setleri yalnız
  `--final-holdout` ile karşılaştırılabilir.

## Parametre fit'i

```
df-studio data fit <id> --method <yöntem> --measurement <dosya> [seçenekler] [--component <id>] [-o <dizin>]
```

Fit yalnız kapıdan geçen, holdout olmayan setlerde çalışır (`FitInput`; holdout/niteliksel/dışlanmış set çıkış 2).
ML ya da vekil model yok.

| yöntem | girdi | model | önerilen parametreler |
|---|---|---|---|
| `dcr-temperature` | tablo T [K], DCR [kcps] (`--x/--y`, `--t-ref`; nokta başına hata `--yerr SÜTUN` ya da tek göreli `--sigma`) | log₂ DCR doğrusal: DCR(T_ref)·2^((T−T_ref)/T₂) | `dark_count_rate_kcps`, `dcr_doubling_temperature_k` |
| `dcr-threshold` | tablo V_th [mV], DCR [Hz] (`--x/--y`; nokta başına hata `--yerr SÜTUN` ya da tek göreli `--sigma` 0.05) | log-doğrusal üstel: DCR(V_th) = DCR_0·exp(−V_th/V_scale) | `dcr_0mv_hz`, `threshold_scale_mv`, `decay_slope_per_mv` |
| `breakdown-temperature` | tablo T [K], V_br [V] | doğrusal | `breakdown_v`, `breakdown_temp_coeff_mv_per_k` |
| `finger` | düşük ışık yük spektrumu (`--gain` ilk tahmin) | genelleştirilmiş Poisson (Vinogradov) × Gauss tepeler, σ_k² = σ₀² + kσ₁² | `crosstalk_prob` (=λ), `gain_spread_sigma` (σ₁/kazanç); kazanç ve elektronik gürültü σ₀ eksen biriminde (notta) |
| `hamburg-finger` | CSV yük histogramı (`--x area_mv_ns --y counts`, `V·s` otomatik `mV·ns`'ye ölçeklenir; `--gain`, `--termination-ohm` 50) | sınırlı parametreli Vinogradov genelleştirilmiş Poisson (`λ ∈ (0, 0.85)`) × Gauss tepeler | `gain_mv_ns`, `gain_50ohm_unamplified` (A_amp=1 notuyla), `gain_spread_sigma`, `gp_lambda`, `crosstalk_prob` (=1−e^{−λ}), `excess_charge_factor` |
| `interarrival` | ardışık karanlık darbe aralığı histogramı t [ns], sayım | iki üstel: (1−P) r e^{−rt} + P (r+1/τ) e^{−(r+1/τ)t} | `dark_count_rate_kcps`, `afterpulse_prob`, `afterpulse_tau_ns` |
| `time-spread` | tek foton zamanlama histogramı (`--jitter` referans titreşimi, `--rebin N`) | Gauss + doğrusal; σ_TTS = √(σ² − jitter²) | `transit_time_spread_ns` |
| `count-rate` | sayaç okumaları t [dk], sayım (`--interval-s`, `--skip-min` ısınma) | ortalama hız; χ² = Poisson dağılım testi | `dark_count_rate_kcps` |
| `pmt-spe-scan` | ≥ 3 çift `--measurement F --bias V`, sütunlar `area_vs`, `counts` (`--v-ref`, `--termination-ohm` 50) | pedestal Gauss + Poisson(μ) 1–4 p.e. Gauss; 1 p.e.'de üstel alt-yükseltilmiş bileşen (m_u `--v-ref`'te serbest, diğerlerinde sabit); log₁₀G = kV + b | `gain` (@ V_ref), `spe_resolution_sigma`, `underamplified_fraction`, `underamplified_mean_frac`, `peak_to_valley` |
| `afterpulse` | aday tablosu (`delay_ns` boş = tetik öncesi, `charge_pe`) + `--events` (`primary_charge_pe`), `--pre-ns`, `--window-ns`, `--threshold` | sayım: (N_pencere − arka plan) / Σ birincil p.e. | `afterpulse_prob`, `afterpulse_charge_weight` |
| `spectrum` | darbe yüksekliği spektrumu [mV] + proje (`--project` ya da eşlemeden) + `--free AD=BAŞ:ADIM:ALT:ÜST` | tam LOD-0 zinciri, sabit seed (ortak rastgele sayılar), sınırlı Nelder–Mead, χ² | serbest bırakılan parametreler (ör. `light_yield_scale`, `gain_spread_sigma`) |

Belirsizlik: analitik fit'lerde Levenberg–Marquardt kovaryansı (χ²/ndf ile ölçekli); simülasyon fit'inde
minimumda sayısal Hessian (cov = 2H⁻¹). Sonuç `calibration/results/<id>/<yöntem>/<bileşen>.dfcomp.json`
(şema `detforge.calibration.suggestion/v1`): fit'ler, veri seti DOI/lisans ve doğrudan yapıştırılabilir
`parameter_overrides`. Dosya varsa üzerine yazılmaz; kütüphane ve projeler otomatik değiştirilmez.

Sınırlar: simülasyon fit'inde başlangıç minimumdan çok uzaksa (fotopik tamamen ölçülen eksenin dışına taşmışsa)
χ² düzleşir; başlangıcı fotopik oranından seçin. Tek bir spektrum ışık verimi / ışık toplama / PDE'yi ayıramaz.

## Holdout doğrulaması

```
df-studio data holdout <id> --measurement <dosya> --suggestion <a.dfcomp.json> [--suggestion <b.dfcomp.json> …] [--project P] [-o <dizin>]
```

- Yalnız holdout setleri (#2, #10) ve yalnız kapıyı geçtiklerinde (`HoldoutInput::open`). `data compare` holdout
  setlerini her zaman reddeder; `data fit` holdout setini hiç kabul etmez (`FitInput`).
- Önerilerdeki `parameter_overrides` birleştirilir (sonraki dosya öncelikli), eşlemeden üretilen projeye
  uygulanır, LOD-0 zinciri bir kez çalışır, mutlak (hizalamasız) karşılaştırma yapılır: fit'lenmiş kazanç/ışık
  verimi fotopik konumunu da doğru vermelidir.
- Çıktı yerel rapor dizini (not included in the public release): rapor dosyaları; `report.md` başında "HOLDOUT VALIDATION"
  bandı ve uygulanan parametreler; `holdout.lock.json` (ölçüm ve öneri dosyalarının SHA-256'sı, zaman). Kilit
  varken komut çalışmaz: holdout raporu bir kez üretilir, "iyi görünene kadar" yeniden denenemez. Kilit yalnız
  elle silinerek kaldırılır; bu durum yerel kayıt defterine işlenmelidir.

## Açık veriyle kalibrasyon ve doğrulama durumu

Doğrulama ve açık veri kalibrasyon sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.
Ham ve türetilmiş açık veri setleri ile kalibrasyon sonuç dosyaları bu açık kaynak sürümde dağıtılmaz (`not included in the public release (see scripts/fetch_and_calibrate.py)`).

Açık lisanslı veri setlerini yerel olarak indirip kalibrasyon fitlerini çalıştırmak için:

```bash
python3 scripts/fetch_and_calibrate.py
```

**Çalışan örnek ve testler:**
- `df-studio data list` ve `cargo test -p df-calib`
- BGO + N2014 örneği: `df-studio run examples/bgo_n2014_cs137.dfproj.json --lod 0 --spice behavioral`
- UI: **Kalibrasyon (EC)** sekmesi (`data-tab="calib"`).
