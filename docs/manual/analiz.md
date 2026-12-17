# Analiz motoru (EA): Python ve ROOT ile veri analizi

DetForge Studio her biten çalışmayı `runs/<run_id>/` altına arşivler (biçim: [veri-bicimi.md](veri-bicimi.md)).
Analiz motoru bu arşivler üzerinde **Python** (WSL'deki conda ortamı) veya **C++/ROOT makrosu** (WSL'deki ROOT,
Cling) çalıştırır. Script'ler iş kuyruğunda ayrı bir iş tipidir: ilerleme, iptal, zaman aşımı, bellek sınırı ve
izole çalışma dizini vardır. Stdout/stderr, tablolar ve grafikler UI'da gösterilir; sonuç tek zip olarak iner.

```
study / sweep ──► runs/<run_id>/            (manifest.json, events.csv, spectrum.csv, …)
                     └─ analysis/<aid>/     analysis.py|.C, stdout.txt, stderr.txt, out/, analysis.json
```

## 1. Kurulum (bir kez)

Python ortamı WSL'de Miniforge ile kurulur (`~/miniforge3`, ortam adı `detforge`: python 3.12, numpy, scipy,
pandas, matplotlib, pyarrow, h5py, openpyxl). ROOT için WSL'de kurulu ROOT kullanılır (`root` komutu, ör. snap).

```bash
# Git Bash'ten (MSYS_NO_PATHCONV, /mnt/c yolunun çevrilmesini önler):
MSYS_NO_PATHCONV=1 wsl -e bash tools/setup_analysis_env.sh
py tools/probe_env.py          # env_profile.json → "analysis": {"python": …, "root": …}
```

`probe_env.py` çalıştırılmadıysa UI'da "Analysis environment not detected" uyarısı çıkar ve script'ler WSL'nin
sistem `python3`'ü ile çalışmaya çalışır (scipy/pandas olmayabilir).

Sınırlar `env_profile.json` → `analysis` bloğundan değiştirilebilir:

| anahtar | varsayılan | anlamı |
|---|---|---|
| `python` | `python3` | WSL içindeki Python yorumlayıcısı |
| `root` | `root` | WSL içindeki ROOT |
| `default_timeout_s` / `max_timeout_s` | 300 / 3600 | Duvar saati sınırı |
| `default_mem_mb` / `max_mem_mb` | 2048 / 16384 | Bellek sınırı (alt sınır 512 MB) |
| `max_output_bytes` | 200 MB | `out/` dizininin toplam boyutu |

## 2. UI: Analysis sekmesi

`df-server` (port 8787) üzerinde **Analysis** sekmesi (doğrudan bağlantı: `http://127.0.0.1:8787/#analysis`):

1. **Run**: arşivlenmiş bir study veya sweep seç (en yeni üstte). Bir study/sweep bittiğinde yeni run otomatik
   seçilir. ↻ listeyi yeniler.
2. **Template**: yerleşik şablonlar (salt-okunur), kendi kopyaların veya boş script. Şablonun açıklaması ve
   ayarları (script'in başındaki değişkenler) altta görünür; şablon run türüne uymuyorsa uyarı çıkar.
3. **Python / C++ / ROOT**: dil seçimi. Editör CodeMirror 5'tir (sözdizimi renklendirme, parantez eşleme).
   Değişiklik varsa başlıkta **● modified** görünür.
4. **Timeout (s)**, **Memory (MB)**: bu çalıştırmanın sınırları.
5. **▶ Run analysis** (Ctrl+Enter): script kuyruğa girer; çalışırken düğme **■ Cancel** olur, stdout/stderr
   canlı akar, script `progress()` çağırırsa ilerleme çubuğu dolar.
6. Sonuç alt sekmeleri: **Plots** (PNG; SVG bağlantısı), **Tables** (`save_table` tabloları, ilk 200 satır;
   CSV indirilebilir), **Console**, **Report** (`report.md`), **History** (bu run üzerindeki önceki analizler;
   tıklayınca yüklenir).
7. **Save copy…** (Ctrl+S): editördeki script'i `analysis/user/<ad>/` altına kendi kopyan olarak kaydeder.
   Ad küçük harf, rakam ve `_` (harfle başlar, en çok 48). Yerleşik şablonlar hiçbir zaman değişmez; yerleşik
   şablondan alınan kopya başlığını, açıklamasını, ayar açıklamalarını ve run türünü devralır. Kopyanın diğer
   dilini de ayrıca kaydedebilirsin. **Delete copy** yalnız kendi kopyalarını siler.
8. **⬇ Run data**: seçili run'ın tamamı zip. **⬇ Analysis result**: gösterilen analizin script'i, çıktı verisi,
   grafikleri ve kısa raporu zip.

## 3. Hazır şablonlar (`analysis/templates/`)

Her şablon Python ve ROOT sürümüyle gelir; iki sürümün sonuçları testte birbirini tutmak zorundadır.

| şablon | run | ne yapar | çıktılar |
|---|---|---|---|
| `photopeak_fwhm` | study | Fotopiki bulur; olay başına tepe değerlerini σ başına 4 kutuyla yeniden histogramlar; Gauss + doğrusal arka plan fiti (pencere 3 kez güncellenir): ortalama, σ, FWHM, çözünürlük ± belirsizlik, χ²/ndf, pull grafiği; motor fitiyle fark | `photopeak_fit.csv`, `photopeak.png/svg` |
| `mca_calibration` | study | Kırpılmamış olaylarda mV↔keV doğrusal ve ikinci derece fit, profil üzerinden INL, tek çizgi (+ orijin) kalibrasyonunun en büyük enerji hatası, keV spektrumu | `calibration.csv`, `calibrated_spectrum.csv`, `calibration.png/svg` |
| `pulse_shape` | study | Örnek darbede taban çizgisi, %10–90 yükselme, %90–10 düşme, önde kenar + ToT, gecikmeli-zayıflatılmış CFD, gürültü başına zaman titreşimi (ns/mV); olay τ dağılımları | `pulse_shape.csv`, `pulse_shape.png/svg` |
| `light_collection` | study | Işık verimi (foton/keV), p.e. verimi, LCE × PDE ve proje LCE'sinden etkin PDE (etkileşim türüne göre); fotopikte 2.355/√N sınırı ve fazlalık gürültü faktörü | `light_collection.csv`, `light_by_interaction.csv`, `light_collection.png/svg` |
| `sweep_compare` | sweep | Büyüklükler parametreye karşı, log-log duyarlılık d ln y / d ln x, raya yakın tepe oranı, kırpılmamış en iyi nokta; `COMPARE_RUNS` ile başka taramaları bindirir | `sweep_summary.csv`, `sweep_compare.png/svg` |

Her şablon `report.md` de yazar. Şablon düzeni: `<id>/{template.json, analysis.py, analysis.C}`
(`template.json` alanları: `id`, `title`, `description`, `applies_to`, `requires`, `languages`, `outputs`,
`settings`, kullanıcı kopyalarında `derived_from`).

## 4. Kendi script'ini yazmak

Script'in çalışma dizini izoledir; çıktılar yalnız `out/` dizinine (`DETFORGE_OUT_DIR`) yazılır ve UI'da
yalnız oradaki dosyalar görünür. Girdi run'ını değiştirme: değişirse kayıtta `input_modified: true` işaretlenir.

### Python: `detforge` modülü

```python
import detforge as df

run = df.load_run()                 # işin run'ı; dışarıda: df.load_run("<run_id>", runs_dir="runs")
run.run_id, run.kind, run.summary   # "study" | "sweep", manifest özeti
run.files, run.has("events.csv"), run.units("events.csv")   # {"edep_kev": "keV", …}
run.report, run.project, run.json("sweep.json")
run.photopeak()                     # motorun fotopik fiti (mean_mv, fwhm_mv, resolution_pct, …)
run.verify()                        # SHA-256 uyuşmayan dosyalar ([] = sağlam)
run.truncated                       # olay listesi arşiv satır sınırında kesildiyse True

ev = run.events()                   # pandas DataFrame; ayrıca spectrum(), waveform(), tracks(), sweep(), table(ad)
rows = run.rows("events.csv")       # pandas'sız: dict listesi
run.to_parquet("events.csv")        # pyarrow ile Parquet (out/ altına)

df.save_table(ev.describe(), "stats", title="Olay istatistiği", index=True)   # out/stats.csv + tables.json
import matplotlib.pyplot as plt
plt.hist(ev.peak_mv, 100); df.save_figure(name="peaks")                       # out/peaks.png + .svg
df.save_text("…", "notes.txt")
df.report("# Başlık\n\nSonuç: …")    # out/report.md'ye ekler (zip'teki rapora girer)
df.progress(i, n)                    # UI ilerleme çubuğu
```

### C++/ROOT: `detforge.h`

Makro dosyası `analysis.C` olur ve `void analysis()` tanımlar. Başlık JSON kütüphanesi gerektirmez.

```cpp
#include "detforge.h"
void analysis() {
  auto run = detforge::Run::current();                 // run.run_id(), run.dir(), run.manifest(), run.has(ad)
  auto ev  = run.table("events.csv");                  // Table: columns, rows, column("peak_mv") → vector<double>
  TH1D* h  = detforge::spectrum_hist(run);             // spectrum.csv → TH1D
  TTree* t = detforge::events_tree(run);               // events.csv sayısal sütunları → TTree
  // detforge::csv_tree(run, "sweep.csv", "sweep");
  std::string rep = detforge::read_text(run.path("report.json"));
  double fwhm = detforge::json_number(rep, "fwhm_mv", rep.find("\"fit\""));
  TCanvas c; h->Draw(); detforge::save_canvas(&c, "spectrum");                  // out/spectrum.png + .svg
  detforge::save_table({"entries", "fwhm_mv"}, {{h->GetEntries(), fwhm}}, "stats", "İstatistik");
  detforge::report("# Başlık");
  detforge::progress(1, 1);
}
```

### Uçtan uca örnek

`examples/analysis/resolution_vs_energy.py`: olayları biriken enerjiye göre kutulayıp her kutuda darbe yüksekliği
yayılımını (FWHM/ortalama) hesaplar ve `a/√E` yasasını fit eder.

**CLI:**

```bash
df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive
#   → Run archive: runs/<run_id>
df-studio analyze <run_id> examples/analysis/resolution_vs_energy.py
#   → a 117.48 r_src 5.20 bins 9; Analysis a… [done] → runs/<run_id>/analysis/<aid>/out
df-studio analyze <run_id> analysis/templates/photopeak_fwhm/analysis.C --timeout 120 --mem 1024
df-studio export <run_id> -o run.zip
```

**UI:** Compute Study (LOD-0) → Analysis sekmesi yeni run'ı seçer → Template: "— empty script —" → örnek
script'i editöre yapıştır → ▶ Run analysis → Plots'ta `resolution_vs_energy.png`, Tables'ta kutu tablosu,
Report'ta fit → **Save copy…** (ör. `resolution_vs_energy`) → **⬇ Analysis result**.

Örnek LYSO projesinde (3892 olay) 511 keV'deki ölçülen yayılım %5.77, `a/√E` fitinden %5.20 çıkar
(a ≈ 117 %·√keV); fark, SiPM doygunluğunun yüksek enerjide pulse yüksekliğini sıkıştırmasından gelir.

## 5. Çalışma ortamı, sınırlar ve güvenlik

- Script WSL'de kendi oturumunda çalışır: `wsl -e setsid -w bash -lc …` → `prlimit --data=<bellek> -- timeout
  -k 5 <süre> <yorumlayıcı>`. İptal veya süre aşımı tüm oturumu (alt süreçler dahil) öldürür.
- Ortam: `DETFORGE_RUN_ID`, `DETFORGE_RUN_DIR` (girdi, salt-okunur kabul edilir), `DETFORGE_OUT_DIR`,
  `DETFORGE_PROGRESS`, `PYTHONPATH=analysis/lib/python`, `ROOT_INCLUDE_PATH=analysis/lib/cpp`, `MPLBACKEND=Agg`,
  `PYTHONNOUSERSITE=1` (`~/.local` paketleri conda ortamını gölgelemesin), `OPENBLAS/OMP/MKL_NUM_THREADS=2`.
- Sonuç durumları: `done`, `failed` (sıfırdan farklı çıkış), `timeout`, `memory` (`MemoryError`,
  `std::bad_alloc`, OpenBLAS ayırma hatası…), `cancelled`, `output-limit` (`out/` sınırı aşıldı).
- Bellek sınırı `RLIMIT_DATA`'dır (yazılabilir özel bellek). Sanal adres alanı (`--as`) sınırı kullanılmaz:
  snap ROOT'un başlatıcısı (Go çalışma zamanı) büyük sanal alan ayırır ve 2 GB altında açılmaz. Python yığını
  (OpenBLAS tamponları) ~300 MB ister; alt sınır bu yüzden 512 MB.
- Aynı anda tek script çalışır (ayrı kuyruk); study kuyruğuyla iş numaralarını paylaşır (`/api/job/{id}`).
- Sunucu yalnız 127.0.0.1'e bağlıdır, kimlik doğrulaması yoktur. `POST /api/analysis/*` istekleri
  `X-DetForge-Client` başlığı ister (tarayıcı dışı kökenler CORS preflight'ında takılır), ayrıca `Host` ve
  `Origin` denetlenir. Kod çalıştıran bir uç nokta olduğundan sunucuyu başka bir arayüze bağlama.
- Analiz dosyaları yalnız kayıtta listelendiyse servis edilir, `Content-Security-Policy: sandbox` ile.

## 6. HTTP API (df-server, 8787)

| uç nokta | açıklama |
|---|---|
| `GET /api/analysis/env` | Yorumlayıcılar, `configured`, süre/bellek varsayılanları ve sınırları |
| `GET /api/analysis/templates` | `{templates: [{id, title, …, origin: "builtin"\|"user"}], invalid: [{name, issues}]}` |
| `GET /api/analysis/template/{builtin\|user}/{id}/{python\|cpp}` | `{source, file, …}` |
| `POST /api/analysis/run` | `{run_id, lang: "python"\|"cpp", source, name?, timeout_s?, mem_mb?}` → 202 `{job_id, analysis_id, run_id}` |
| `POST /api/analysis/user` | `{id, lang, source, title?, description?, derived_from?, applies_to?}` → kaydedilen kopya |
| `POST /api/analysis/user/{id}/delete` | Kullanıcı kopyasını siler |
| `GET /api/job/{id}`, `POST /api/job/{id}/cancel` | İş durumu (`result` = analiz kaydı) / iptal |
| `GET /api/run/{id}/analyses`, `/analysis/{aid}[/log\|/file/{ad}\|/export.zip]` | Kayıtlar, canlı log, dosyalar, sonuç zip'i ([veri-bicimi.md](veri-bicimi.md)) |

Analiz sonucu zip'i: `<aid>/report.md` (kaynak bilgisi, durum, süre, sınırlar, çıktı listesi, gömülü PNG'ler,
ardından script'in kendi raporu), script, `analysis.json`, `stdout.txt`, `stderr.txt`, `out/*`,
`input/manifest.json`, `input/project.dfproj.json`.

## 7. Sorun giderme

| belirti | neden / çözüm |
|---|---|
| `ModuleNotFoundError: scipy` | Ortam tespit edilmemiş: `setup_analysis_env.sh` + `probe_env.py` |
| `No module named 'six'` (pandas) | `~/.local` paketleri; script ortamında `PYTHONNOUSERSITE=1` zaten var, elle denerken de verin |
| `memory` durumu, küçük bir script'te | Bellek sınırını artırın (Python yığını ≥512 MB) |
| ROOT: `failed` — "the macro must define void analysis()" | ROOT dosya adıyla aynı fonksiyonu çağırır; yoksa yalnız uyarır. `void analysis()` tanımlayın |
| `This server has no analysis API` | UI eski sunucudan (7878) açılmış; `df-server` (8787) kullanın |
| `409` analiz zip'inde | Analiz henüz bitmedi |
