# Optimizasyon & UQ — `df-opt`

> UI sekmesi: **Optimizasyon & UQ** (`ui/index.html` paneli `tab-optuq`).
> Sunucu API'si: `POST /api/opt` (`crates/df-server/src/opt_api.rs`), iş kuyruğu `df-server` (varsayılan port `8787`, `--port` ile değiştirilebilir).
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

## Amaç

`df-opt` crate'i, pahalı dedektör simülasyonları (ör. LYSO kalınlığı, SiPM aşırı gerilimi `V_ov`, TIA bant genişliği) üzerinde tasarım optimizasyonu ve belirsizlik nicelendirmesi yapmak için saf Rust çekirdeği sağlar:
- **Bayesian Optimizasyon:** Latin Hiperküp (LHS) başlangıç tasarımı + Gaussian Süreç (GP: Matérn-5/2 ve RBF, ARD lengthscale, Cholesky marjinal olasılık) + kazanım işlevleri (`EI`, `UCB`, `PI`, kısıtlı `cEI`).
- **Monte Carlo UQ & Sobol Duyarlılık:** MCM / LHS / Sobol örnekleme, korelasyonlu girdi üretimi (`rho`), birinci (`S_i`) ve toplam (`S_Ti`) Sobol duyarlılık indeksleri ile `%68` ve `%95` güven aralıkları.
- **Çok-Amaçlı Pareto Cephesi:** Baskın olmayan çözüm kümesi çıkarımı (ör. CTR vs enerji çözünürlüğü ödünleşimi).

Tüm genel giriş noktaları **paniksizdir**: geçersiz yapılandırmalar `OptError` (`Result`) / HTTP `400` ile raporlanır.

## İş akışı

`POST /api/opt` → `202 {job_id}` → `GET /api/job/{id}` (progress: `opt_setup`,
`opt_evaluate`, `opt_finalize`) → iş `done` olunca `job.result` rapor JSON'idir.
İptal: `POST /api/job/{id}/cancel`.

## İstek alanları ve sınırlar

| Alan | Değerler | Varsayılan | Sınır |
|---|---|---|---|
| `mode` | `bayes` \| `uq` \| `pareto` | `bayes` | — |
| `benchmark` | `branin` \| `hartmann6` \| `ishigami` | `branin` | `pareto` modunda yok sayılır (ZDT1 kullanılır) |
| `seed` | tam sayı | 12345 | — |
| `bounds` | boyut başına `[lo, hi]` | benchmark başına varsayılan (aşağıda) | UI'da düzenlenmez; API'den verilebilir |
| `n_init` | başlangıç tasarımı (bayes) | 8 | 2..256 |
| `n_iter` | GP iterasyonu (bayes) | 24 | 0..256 |
| `n_samples` | örnek/kandidat (uq, pareto) | 4096 | 8..8192 |
| `sampling` | `mcm` \| `lhs` \| `sobol` (uq) | `lhs` | — |
| `acquisition` | `ei` \| `ucb` \| `poi` (bayes) | `ei` | — |
| `rho` | girdi korelasyonu, yalnız `uq` | 0 | [0, 1) |

Benchmark varsayılan sınırları: Branin `[-5,10]×[0,15]` (2B), Hartmann-6 `[0,1]^6`,
Ishigami `[-π,π]^3`.

## Modlar ve rapor alanları

- **bayes**: LHS başlangıç tasarımı + GP (Matérn-5/2) surrogate; iterasyon başına
  acquisition maksimizasyonu. Rapor: `convergence` (en iyi'ye kadar eğrisi), `best_f`,
  `best_x`, `gp_log_marginal_likelihood`, `samples` (≤256 örnek), `elapsed_ms`.
- **uq**: benchmark sınırları üzerinde örnekleme (MCM/LHS/Sobol, `rho>0` ise korelasyonlu),
  Sobol duyarlılık indeksleri + %68/%95 güven aralıkları. Rapor: `mean`, `std`,
  `sobol_first`/`sobol_total` (boyut başına vektör), `ci68`, `ci95`, `samples`.
- **pareto**: LHS adayları çift-amaçlı ZDT1 test problemi üzerinden; Pareto frontu.
  Rapor: `front.points` (amaç vektörleri), `dominated`, `candidates`, `n_candidates`.

## Çalışan örnek ve testler

- **Uçtan uca benchmark ve LYSO+SiPM+TIA tasarım örneği:**
  ```bash
  cargo test -p df-opt --test v_opt_uq_benchmark
  ```
  Branin (2B), Hartmann-6D, Ishigami (3B) ve gerçek LOD-0 LYSO + S14160-3050HS + TIA zincirinde 240 noktalı Pareto taraması + 8 MC tekerrürlü güven bandı + 64 değerlendirmeli BO çalıştırıp not included in the public release (see scripts/fetch_and_calibrate.py) üretir.
- **Birim ve sunucu kuyruğu testleri:** `cargo test -p df-opt -q` ve `cargo test -p df-server opt_`.
- **UI / HTTP örneği:** `df-server` açıkken **Optimizasyon & UQ** sekmesinde veya `POST /api/opt` gövdesiyle `{"mode":"uq","benchmark":"ishigami","seed":1,"n_samples":64}`.

## Ölçülen benchmark (`v_opt_uq`, 2026-12-13, **PASS — tüm ölçütler**)

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (`acceptance` sınırları `benchmark.json` içinde önceden sabitlendi):

| Metrik | Ölçülen (`result.json`) | Kriter |
|---|---|---|
| `v1` BO Branin regret (`64` başlangıç + `24` iter. = `88` eval, bütçe `≥ 64`; `f_min = 0.40533`, random `0.6831`) | `0.00744` | `≤ 2.0` ✓ |
| `v1` BO Hartmann-6D regret (`256` eval; `f_min = -3.0820`, random `-1.8220`) | `0.2403` | `≤ 0.5` ✓ |
| `v2` Ishigami Sobol `S_i`/`S_Ti` max abs err (`65 536` örnek) | `4.14e-5` | `≤ 0.02` ✓ |
| `v3` LOD-0 LYSO+SiPM+TIA nominal CTR (tam-skala %) | `1.19 %` | `≤ 25 %` ✓ |
| `v3` LOD-0 LYSO+SiPM+TIA nominal çözünürlük (FWHM/ort.) | `5.80 %` | `≤ 20 %` ✓ |
| `v3` Pareto front boyutu (`240` tasarım noktası, yayılım `2.66`) | `27` | `2..200` ✓ |
| `v3` CI95 rel. yarı-genişlik (CTR / çözünürlük) | `0.452 / 0.016` | `≤ 0.5` ✓ |

## Bilinen sınırlar

- UI'da sınır (bounds) düzenlenemez; API varsayılanlarını kullanır.
- `samples` çıktısı 256 örnek ile sınırlıdır (`MAX_SAMPLES_OUT`); tam örneklemesi döndürülmez.
- GP çekirdeği Matérn-5/2 sabitidir; çekirdek hiperparametre optimizasyonu yoktur (`rho` yalnız
  `uq` modunun korelasyonlu girdi üreticisindedir, GP'yi etkilemez).
- `pareto` modu yalnız ZDT1 bilir; `benchmark` alanı yok sayılır.
- Sobol indeksleri sayısal türev (fark) tabanlıdır; yüksek gürültülü fonksiyonlarda sapma ÖLÇÜLMEDİ.

## Ters Tasarım (Inverse Design) Pareto Motoru (`crates/df-opt/src/inverse.rs`)

- `POST /api/inverse-design` ve Python `detforge.inverse_design(...)` uçları, kullanıcının hedef kısıtlarından (`energy_kev`, `max_ctr_ps`, `max_fwhm_pct`, `min_efficiency_pct`, `max_budget_usd`, `max_length_mm`) 6 sintilatör × 4 SiPM × 3 optik kaplama × 8 uzunluk × 3 kesit × 3 TIA bant genişliği uzayını tarar; tüm kısıtları sağlayan en iyi mimariyi ve 3-amaçlı **Pareto cephesini (CTR vs FWHM vs Maliyet)** döndürür.
