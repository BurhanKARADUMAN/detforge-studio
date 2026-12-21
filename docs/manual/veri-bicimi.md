# Çalıştırma arşivi ve veri biçimi (`detforge.run/v1`)

DetForge Studio her biten çalışmayı (study veya sweep) proje kökündeki `runs/<run_id>/` dizinine yazar.
Bu dizin analiz script'lerinin, dışa aktarmanın ve zip indirmenin tek veri kaynağıdır. Biçim sürümlüdür:
`manifest.json` içindeki `schema` alanı değişmeden kalan her sürümde dosya adları, sütun adları ve birimler
geriye dönük uyumludur. Yeni dosya veya sütun eklenebilir; var olan sütun kaldırılmaz veya anlamı değişmez.

## Ne zaman yazılır?

| Kaynak | Arşiv |
|---|---|
| `df-server` (8787) iş kuyruğu, `POST /api/run` | Her başarılı iş. İş sonucunda `result.run_id` (hata olursa `result.archive_error`). |
| `POST /api/sweep` | Her başarılı tarama. Yanıtta `run_id`. |
| `df-studio run … --archive` | Yalnız `--archive` verilirse. |
| `df-studio sweep … --archive` | Yalnız `--archive` verilirse. |

Arşivleme hatası çalışmayı başarısız saymaz; sonuç yine döner.

## Run id

`YYYYMMDD-HHMMSS-NNN` (UTC zaman damgası + sıra numarası), örn. `20261205-230133-000`. Yalnız harf, rakam,
`-` ve `_` içerir; en çok 64 karakterdir. Bu kurala uymayan dizinler arşiv araçları tarafından yok sayılır.

## Atomiklik

Arşiv önce gizli `runs/.tmp-<run_id>-<pid>/` dizininde kurulur; `manifest.json` en son yazılır ve dizin tek
bir yeniden adlandırma ile `runs/<run_id>/` olur. Bu yüzden run id adlı ve geçerli manifest'i olan her dizin
eksiksizdir. Yarıda kalan `.tmp-*` dizinleri `df-studio runs prune` ile (1 saatten eskiyse) temizlenir.

## Dizin içeriği — study

| Dosya | Biçim | İçerik |
|---|---|---|
| `manifest.json` | json | Run tanımı ve dosya listesi (aşağıda) |
| `project.dfproj.json` | json | Çalıştırılan proje (`--set` geçersiz kılmaları uygulanmış) |
| `report.json` | json | Tam çalışma raporu (iş sonucundaki `report` ile aynı yapı) |
| `spectrum.csv` | csv | MCA darbe yüksekliği spektrumu + fotopik Gauss fiti |
| `events.csv` | csv | Olay başına zincir: birikim → sensör → ön yükselteç tepe değeri |
| `timing.csv` | csv | Zamanlanan olayların LE/CFD zaman damgaları (zamanlama açıksa) |
| `waveform.csv` | csv | Temsilî tek darbe (gürültüsüz) |
| `tracks.csv` | csv | Örneklenmiş Geant4 yörüngeleri (yalnız LOD-1/2) |
| `g4/events.csv` | csv | Geant4 runner'ın ham olay çıktısı (LOD-1/2) |
| `g4/tracks_sample.json` | json | Örneklenmiş yörüngeler, ham biçim (LOD-1/2) |
| `g4/step2_hits.root` | root | ROOT ntuple `Events` (LOD-1/2) |
| `g4/summary.txt` | text | Runner süreç sayaçları, `anahtar=değer` |
| `g4/optical_summary.json` | json | LOD-2 optik foton toplamları, ölçülen ışık toplama verimi |
| `spice/<deck>.cir` | spice | Çapa darbeleri için kullanılan SPICE deck'i (SPICE çalıştıysa) |
| `spice/<waveform>.csv` | spice | SPICE çapa darbesi dalga biçimleri |

Motorun üretmediği dosyalar yazılmaz; hangi dosyaların var olduğunu her zaman `manifest.json`'dan okuyun.

## Dizin içeriği — sweep

| Dosya | Biçim | İçerik |
|---|---|---|
| `manifest.json` | json | Run tanımı |
| `project.dfproj.json` | json | Taramanın temel projesi |
| `sweep.json` | json | Tam tarama raporu |
| `sweep.csv` | csv | Tarama noktası başına bir satır |

## CSV kuralları

- UTF-8, `,` ayırıcı, `\n` satır sonu, ilk satır başlık. Metin alanları gerekiyorsa `"` ile tırnaklanır.
- Sayılar kayıpsız yazılır (en kısa geri dönüşümlü ondalık gösterim): okunan değer motorun hesapladığı
  `f64` ile bit düzeyinde aynıdır.
- Boş alan = değer yok (ör. fit başarısız) veya sonlu değil (NaN/∞).
- Sütun adlarında birim sonek olarak bulunur (`_kev`, `_mv`, `_ns`, `_pc`, `_mm`, `_pct`); birimler ayrıca
  `manifest.json` → `files[].columns[].unit` alanında da yazılıdır.

### `events.csv`

Olaylar transport, sensör ve elektronik aşamaları arasında satır satır hizalıdır. Yalnız sintilatörle
etkileşen birincil olaylar listelenir (`summary.total_primaries` toplam birincil sayısıdır).

| Sütun | Birim | Anlam |
|---|---|---|
| `event_id` | — | Birincil olay numarası (transport motorunun numaralandırması) |
| `edep_kev` | keV | Sintilatörde biriken enerji |
| `interaction` | — | Baskın etkileşim (`photoelectric`, `compton`, …) |
| `n_optical_photons` | — | Üretilen sintilasyon fotonu |
| `n_pe` | — | Algılanan fotoelektron (PMT) veya ateşlenen mikrohücre (SiPM) |
| `charge_pc` | pC | Sensör çıkış yükü |
| `tau_rise_ns` | ns | Darbe yükselme zaman sabiti |
| `tau_fall_ns` | ns | Darbe düşme zaman sabiti |
| `peak_mv` | mV | Ön yükselteç çıkış tepe değeri (gürültü ve ray kırpması dahil) |

### `spectrum.csv`

| Sütun | Birim | Anlam |
|---|---|---|
| `bin_center_mv` | mV | MCA kutusu merkezi |
| `counts` | — | Kutudaki olay sayısı |
| `fit_counts` | — | Fotopik Gauss fitinin kutu merkezindeki değeri (fit dışında 0) |

Fit parametreleri (ortalama, σ, FWHM, çözünürlük, R²) `report.json` → `analysis.mca.fit` içindedir.
Sensörün simüle edildiği çalışma noktası (sıcaklık, V_br(T), aşırı gerilim, kazanç, crosstalk, etkin PDE,
DCR, afterpulse olasılığı, pencere başına karanlık sayım) `report.json` → `sensor_operating_point` içindedir
(alanlar ve modeller: [sensor-modeli.md](sensor-modeli.md)).

### `timing.csv`

| sütun | birim | açıklama |
|---|---|---|
| `event_id` | — | Olay numarası (`events.csv` ile aynı) |
| `n_pe` | — | Zaman damgasında kullanılan foto-elektron (SiPM: ateşlenen hücre) |
| `t_le_ns` | ns | Leading-edge zamanı (boş = eşik aşılmadı) |
| `t_cfd_ns` | ns | Sabit kesir zamanı (boş = darbe yok) |

Özet (σ, FWHM, CTR, seçim, eşik) `report.json` → `timing`; manifest özetinde `ctr_le_fwhm_ps`,
`ctr_cfd_fwhm_ps`. Model: [sensor-modeli.md](sensor-modeli.md#zamanlama).

### `waveform.csv`

| Sütun | Birim | Anlam |
|---|---|---|
| `t_ns` | ns | Darbe başlangıcından itibaren zaman |
| `current_ua` | µA | Ön yükseltece giren sensör akımı |
| `voltage_mv` | mV | Ön yükselteç çıkış gerilimi |

### `tracks.csv`

| Sütun | Birim | Anlam |
|---|---|---|
| `event_id` | — | Yörüngenin ait olduğu olay |
| `point` | — | Yörünge üzerindeki nokta sırası |
| `x_mm`, `y_mm`, `z_mm` | mm | Konum |
| `pdg` | — | PDG parçacık kodu (22 = γ, 11 = e⁻, …) |

### `sweep.csv`

| Sütun | Birim | Anlam |
|---|---|---|
| `value` | parametrenin birimi | Taranan parametre değeri |
| `interaction_eff_pct` | % | Etkileşen birincil oranı |
| `mean_charge_pc` | pC | Ortalama sensör yükü |
| `photopeak_mv` | mV | Fotopik ortalaması |
| `fwhm_mv` | mV | Fotopik FWHM |
| `resolution_pct` | % | Enerji çözünürlüğü (FWHM / ortalama) |
| `r_squared` | — | Fotopik fit R² |
| `clipped_events` | — | SPICE alt kümesinde çıkış rayında kırpılan olay sayısı (SPICE yoksa 0) |
| `clipped_fraction_pct` | % | Tepesi çıkış rayının %8'i içinde kalan (kırpılmış ya da sıkışmış) darbe oranı, tüm olaylar |
| `cache_hits` | — | Önbellekten gelen aşama sayısı |
| `total_stages` | — | Boru hattındaki aşama sayısı |
| `elapsed_ms` | ms | Noktanın duvar saati süresi |

## `manifest.json`

```json
{
  "schema": "detforge.run/v1",
  "run_id": "20261205-230133-000",
  "kind": "study",
  "created_unix": 1796511693,
  "df_version": "0.1.0",
  "project_name": "LYSO 3x3x20mm + …",
  "label": "job",
  "options": { "lod": "lod0", "spice": "behavioral" },
  "summary": {
    "resolved_lod": "lod0", "transport_backend": "…", "electronics_backend": "…",
    "source_energy_kev": 511.0, "total_primaries": 5000, "events": 2381,
    "detected_fraction_pct": 47.6, "mean_charge_pc": 590.1,
    "photopeak_mv": 678.2, "fwhm_mv": 70.4, "resolution_pct": 10.4
  },
  "files": [
    { "name": "events.csv", "format": "csv", "description": "…", "bytes": 371619,
      "sha256": "…", "rows": 2381,
      "columns": [ { "name": "edep_kev", "unit": "keV", "description": "…" } ] }
  ],
  "truncated": [],
  "skipped": []
}
```

- `kind`: `study` veya `sweep`. Sweep özetinde `parameter`, `unit`, `points`, arka uçlar bulunur.
- `files[].sha256`: dosyanın tam baytlarının SHA-256'sı; `bytes` boyutu, `rows` CSV veri satırı sayısı
  (başlık hariç).
- `truncated`: satır sınırı nedeniyle kırpılan dosyalar (`file`, `rows_written`, `rows_total`).
- `skipped`: kopya boyut sınırını aştığı için kopyalanmayan motor dosyaları (`name`, `bytes`, `reason`).

## Boyut yönetimi

Geant4 olay listeleri ve ROOT dosyaları yüzlerce MB olabilir. Bu yüzden:

- **Toplam sınır:** df-server her arşivden sonra `runs/` toplamını sınırlar (varsayılan 5 GiB). Sınır
  aşılırsa en eski, sabitlenmemiş run'lar silinir; az önce yazılan run ve sabitlenmiş run'lar hiç silinmez.
  `df-server --runs-max-gb <GB>` ile değiştirilir; `0` sınırı kapatır.
- **Olay satır sınırı:** `events.csv` en çok 1 000 000 satır içerir (`df-server --events-max-rows <N>`).
  Kırpma `manifest.json` → `truncated` alanında raporlanır.
- **Kopya sınırı:** 512 MiB'den büyük motor yan dosyaları (ör. ROOT) kopyalanmaz; `skipped` alanında raporlanır.

Komut satırından:

```text
df-studio runs list [--json]
df-studio runs stats [--json]
df-studio runs prune [--invalid] [--older-than 7d] [--keep N] [--max-size 5GB] [--all] [--dry-run] [--json]
df-studio runs pin <run_id>      # PINNED işareti: prune ve otomatik sınır bu run'ı silmez
df-studio runs unpin <run_id>
```

`prune` seçicilerinden herhangi birine uyan run'ı siler (OR); seçici verilmezse hiçbir şey silmez.
`--dry-run` yalnız listeler. Manifest'i olmayan veya bozuk dizinler yalnız `--invalid` veya `--all` ile silinir.

## Dışa aktarma

### HTTP API (df-server, 8787)

| İstek | Yanıt |
|---|---|
| `GET /api/runs` | `{runs: [{run_id, kind, project_name, label, created_unix, bytes, pinned, problem, summary}]}`, en yeni önce. Sunucu yeniden başlasa da arşivden okunur. |
| `GET /api/run/{id}` | `manifest.json` + `pinned` |
| `GET /api/run/{id}/files` | `{run_id, files}` (manifest dosya listesi) |
| `GET /api/run/{id}/file/{ad}` | Dosyanın kendisi (ör. `file/g4/step2_hits.root`). Yalnız manifest'te listelenen dosyalar verilir. |
| `GET /api/run/{id}/export.zip` | Run'ın tamamı tek zip: `<id>/README.txt`, `<id>/manifest.json`, `<id>/report.md` (+ çizilecek veri varsa `<id>/report.png`) ve tüm dosyalar (ROOT sıkıştırılmadan saklanır). |
| `GET /api/run/{id}/report` | `{run_id, provenance:{seed, seed_is_default, run_version, report_version, project_sha256, project_hash_ok}, markdown, has_png}` |
| `GET /api/run/{id}/report.md` | Koşu raporu (Markdown, ek olarak indirilir: `<id>-report.md`) |
| `GET /api/run/{id}/report.png` | Rapor grafiği (study: MCA spektrumu + fotopik fiti; sweep: değer → çözünürlük, yoksa etkileşim verimi). Çizilecek veri yoksa 404. |
| `POST /api/run/{id}/pin`, `/unpin` | Sabitleme işareti |
| `GET /api/run/{id}/analyses` | Run üzerindeki analizlerin kayıtları (`analysis.json`) |
| `GET /api/run/{id}/analysis/{aid}` | Tek analiz kaydı (bitmediyse `status: "running"`) |
| `GET /api/run/{id}/analysis/{aid}/log` | Canlı `{stdout, stderr}` kuyrukları |
| `GET /api/run/{id}/analysis/{aid}/file/{ad}` | Script, `analysis.json`, `stdout.txt`/`stderr.txt` veya kayıtta listelenen `out/…` dosyası |
| `GET /api/run/{id}/analysis/{aid}/export.zip` | Analiz sonucu tek zip: `<aid>/report.md` (özet + scriptin kendi raporu), script, `analysis.json`, loglar, `out/*`, `input/manifest.json` + `input/project.dfproj.json`. Bitmemiş analiz → 409. |

Hatalar ortak `{ok:false, kind, error, issues}` biçimindedir (geçersiz id → 400, olmayan run/dosya → 404).

**Güvenlik:** Sunucu yalnız 127.0.0.1'e bağlanır ve kimlik doğrulaması yoktur. Bu yüzden her istekte `Host`
başlığı `127.0.0.1:<port>` veya `localhost:<port>` olmalıdır (DNS rebinding koruması); GET dışındaki isteklerde
yabancı bir `Origin` başlığı reddedilir (CSRF koruması). İkisi de `kind: "forbidden"`, HTTP 403 döner. Run
dosyaları `Content-Security-Policy: sandbox` ile sunulur; arşivdeki bir SVG/HTML bu kökende script çalıştıramaz.

### Komut satırı

```text
df-studio export <run_id> [-o <dosya.zip>]     # varsayılan: <run_id>.zip
df-studio report <run_id> [-o <dizin>]         # <run_id>-report.md (+ .png), varsayılan: .
```

### Koşu raporu (Markdown + PNG)

Rapor her istekte arşivden yeniden üretilir; run dizinine hiçbir şey yazılmaz. UI'de Analiz sekmesinde
"⬇ Rapor" ve (grafik varsa) "⬇ Grafik" düğmeleri, "⬇ Koşu verisi" ise raporu da içeren zip'i indirir.
Örnek üretmek için `df-studio run examples/lyso_sipm_tia.dfproj.json` komutunu çalıştırın (LYSO örneği, LOD-0, behavioral SPICE).

İçerik:

- **Yeniden üretilebilirlik:** koşu kimliği, tür, proje, etiket, oluşturulma zamanı (UTC), **tohum** (arşivdeki
  `project.dfproj.json` içindeki `source.seed`; alan yoksa şema varsayılanı "(projede yok; şema varsayılanı)"
  notuyla), **DetForge sürümü** (koşuyu yazan ve raporu üreten ayrı ayrı; farklıysa uyarı), **proje SHA-256**
  (manifest'teki değer; dosya yeniden hash'lenir, uyuşmazsa **UYUŞMUYOR** yazılır), LOD/SPICE seçimi ve aynı
  koşuyu yeniden üreten `df-studio run …` / `df-studio sweep …` komutu.
- **Özet:** manifest `summary` alanı (sayılar 6 ondalığa yuvarlanır, boş değer "—").
- **Grafik:** `report.png` (720×400, indekslenmiş renk). Eksen başlıkları ve birimleri grafik altındaki açıklamadadır.
- **Dosyalar:** her dosyanın biçimi, boyutu, satır sayısı ve SHA-256'sı; kısaltılan/atlanan dosyalar "Sınırlar"da.

Sınırlar: Tohum veya proje dosyası arşivde yoksa değer uydurulmaz, "ÖLÇÜLMEDİ" yazılır. Grafik yalnız
`spectrum.csv` (study) veya `sweep.csv` (sweep) varsa üretilir; eksen etiketleri yalnız sayıdır (yerleşik
3×5 piksel yazı tipi). PNG sıkıştırılmamış zlib blokları kullanır (~290 kB); zip içinde sıkıştırılır.
Rapordaki komutla yeniden koşunun eski sonuçla bit-özdeşliği ayrıca test edilmedi (ÖLÇÜLMEDİ); farklı
sürüm veya ortamda (Geant4/ngspice) sonuç değişebilir.
