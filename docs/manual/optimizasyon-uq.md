# Optimizasyon & UQ — `df-opt`

> UI sekmesi: **Optimizasyon & UQ** (`ui/index.html` paneli `tab-optuq` · mod etiketi `MC UQ (Sobol · Saltelli/Jansen)` · KPI etiketi `Sobol S₁ / S_T (Saltelli/Jansen)`).
> Sunucu API'si: `POST /api/opt` (`crates/df-server/src/opt_api.rs`), iş kuyruğu `df-server` (varsayılan port `8787`, `--port` ile değiştirilebilir).
> English guide: [`docs/manual/en/optimization-uq.md`](en/optimization-uq.md).
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

## Amaç

`df-opt` crate'i, pahalı dedektör simülasyonları (ör. LYSO kalınlığı, SiPM aşırı gerilimi `V_ov`, TIA bant genişliği) üzerinde tasarım optimizasyonu ve belirsizlik nicelendirmesi yapmak için saf Rust çekirdeği sağlar:
- **Bayesian Optimizasyon:** Latin Hiperküp (LHS) başlangıç tasarımı + Gaussian Süreç (GP: Matérn-5/2 ve RBF, ARD lengthscale, Cholesky marjinal olasılık) + kazanım işlevleri (`EI`, `UCB`, `PI`, kısıtlı `cEI`).
- **Monte Carlo UQ & Sobol Duyarlılık:** MCM / LHS / Sobol örnekleme, korelasyonlu girdi üretimi (`rho`, Gauss kopula), simetrikleştirilmiş **Saltelli (2010) / Jansen (1999)** tahmincisiyle birinci derece (`S_1` / `sobol_first`) ve toplam etki (`S_T` / `sobol_total`) Sobol duyarlılık indeksleri ile `%68` ve `%95` güven aralıkları.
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
- **uq**: benchmark sınırları (`bounds`) üzerine eşlenmiş iki bağımsız örnek matrisi (`A`, `B`; `sampling: "sobol"` için `2d` boyutlu düşük-discrepancy dizisi ikiye bölünür, `rho > 0` ise Gauss kopula ile korelasyonlu girdi üretilir) üzerinden gerçek varyans tabanlı **Saltelli (2010) / Jansen (1999)** Sobol duyarlılık indeksleri (`df_opt::sobol_indices_saltelli`) ve %68/%95 güven aralıkları hesaplanır.
  - Rapor alanları: `mean`, `std`, `sobol_estimator` (`"saltelli_jansen"`), `sobol_first` (`S_1`), `sobol_total` (`S_T`), `ci68`, `ci95`, `warnings`, `samples`.
  - **Kullanımdan kalkacak (deprecated) eski alan — `mean_fix_ratio`:** Önceki sürümlerde yanlışlıkla `sobol_*` adıyla dönen tek-matrisli ortalama-sabitleme (frozen-mean) artık varyans oranları (`df_opt::mean_fix_ratio`: `residual_var_ratio = Var(f_{-i}) / V` ve `complement_ratio = 1 - Var(f_{-i}) / V`) geriye dönük geçiş için ayrı `mean_fix_ratio` nesnesine taşınmıştır (`deprecated: true`, `deprecation_note` ile gelecek sürümde kaldırılacağı belirtilir). Gerçek Sobol indeksleri değildir; yeni entegrasyonlar `sobol_first` ve `sobol_total` alanlarını kullanmalıdır.
  - **Uyarılar (`warnings`):** `rho > 0` olduğunda (Saltelli/Jansen bağımsız girdi varsayımı nedeniyle yaklaşım uyarısı) ve `sampling: "sobol"` ile `n_samples` ikinin kuvveti olmadığında açık uyarı metinleri döndürülür.
  - **Ishigami analitik referansı** (`f(x) = sin(x1) + 7 sin^2(x2) + 0.1 x1^3 sin(x3)`, `[-π, π]^3`, `df_opt::ishigami_variance(7.0, 0.1)`): `mean = 3.5`, `std ≈ 2.7040`, `S_1 ≈ [0.0684, 0.8377, 0.0000]`, `S_T ≈ [0.1623, 0.8377, 0.0939]`.
  - **Yöntem notu (belirsizlik bütçesi):** parametre başına `variance`/`sigma`/`share_of_total_pct` gerçek bir varyans ayrışımı değil, sezgisel paylaştırmadır: `param_var · S_Ti / ΣS_T`. Etkileşimli modellerde (`ΣS_T > 1`) etkileşim varyansı etkileşen parametrelere bölünür ve paylar `S_1` ile tutarsız olabilir; bu durumda `warnings` içine açıklayıcı uyarı eklenir. Kesin atıf için `sobol_first` ve `sobol_total` kullanılmalıdır.
  - Arayüzde mod adı `MC UQ (Sobol · Saltelli/Jansen)`, KPI kart başlığı `Sobol S₁ / S_T (Saltelli/Jansen)` olarak görünür ve boyut başına `x1..xd` çiftleriyle varsa ilk uyarıyı gösterir.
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
- `POST /api/opt` `uq` modu gerçek varyans tabanlı Saltelli/Jansen tahmincisini (`sobol_estimator: "saltelli_jansen"`, `sobol_first`, `sobol_total`) kullanır; korelasyonlu girdilerde (`rho > 0`) sütun değişimi korelasyonu kırdığı için sonuçlar yalnızca bağımsız girdi yaklaşımıdır (`warnings` ile bildirilir). Eski tek-matrisli ortalama-sabitleme oranları `mean_fix_ratio` (`deprecated: true`) altında tutulur ve gelecek bir sürümde kaldırılacaktır. Yüksek gürültülü fonksiyonlarda sapma ÖLÇÜLMEDİ.

## Ters Tasarım (Inverse Design) Pareto Motoru (`crates/df-opt/src/inverse.rs`)

- `POST /api/inverse-design` ve Python `detforge.inverse_design(...)` uçları, kullanıcının hedef kısıtlarından (`energy_kev`, `max_ctr_ps`, `max_fwhm_pct`, `min_efficiency_pct`, `max_budget_usd`, `max_length_mm`) 6 sintilatör × 4 SiPM × 3 optik kaplama × 8 uzunluk × 3 kesit × 3 TIA bant genişliği uzayını tarar; tüm kısıtları sağlayan en iyi mimariyi ve 3-amaçlı **Pareto cephesini (CTR vs FWHM vs Maliyet)** döndürür.

## Belirsizlik Bütçesi Çekirdeği (`crates/df-opt/src/budget.rs`)

> Adım adım arayüz/API kullanımı, dağılım ve Sobol formülleri, yerleşik ileri modeller, kod sınırları ve güvenilmeyecek durumlar için ayrıntılı kılavuz: [`belirsizlik-butcesi.md`](belirsizlik-butcesi.md) (EN: [`en/uncertainty-budget.md`](en/uncertainty-budget.md)).

- `df_opt::compute_uncertainty_budget` (ve `df_opt::uq` altından dışa aktarımı), bir dedektör sonucunun (**enerji FWHM**, **LCE**, **CTR**, **verim** veya özel model) toplam varyansını **istatistiksel** (`statistical`) + **girdi parametresi** bileşenlerine ayırır.
- Girdi örneklemesi için `df_opt::uq` (`sample_inputs`, Gauss kopula tabanlı `sample_correlated`), duyarlılık sıralaması için simetrikleştirilmiş Saltelli (2010) / Jansen (1999) `sobol_indices_saltelli` (en çok katkı yapandan aza sıralı `sobol_total` ve ana etki `sobol_first`) ve güven aralıkları için `confidence_intervals` (%68 / %95) kullanılır. Sobol örneklemesinde `N` ikinin kuvveti değilse veya `rho > 0` (korelasyonlu girdide Sobol yorumunun sınırı) ise `warnings` alanında açık uyarı döndürülür.
- Her girdi parametresinin belirsizlik kaynağı çıktıda açıkça raporlanır: `veri sayfası` (`datasheet`), `kullanıcı` (`user`) veya `varsayım` (`assumption`). Kaynağı belirtilmeyen (`None` / boş) girdiler otomatik olarak `"varsayım"` (`source_was_assumed: true`) diye etiketlenir.
- Sunucu API'si: `POST /api/uncertainty-budget` (yerleşik `resolution_budget`, `lce`, `ctr`, `efficiency` ve `linear` modelleri) ve geriye dönük uyumlu `POST /api/resolution-budget` (isteğe bağlı `parameter_uncertainties` + `statistical_sigma_pct` desteği).
- Arayüz görünümü (**UQ.2**, `experimental`, yeni sekme eklenmeden mevcut sekmelerde):
  - **MCA Spektroskopi (`#tab-mca`)**: Çalışma hesaplandığında `#mcaUqBudgetBox` enerji FWHM sonucunu `değer ± belirsizlik [%]`, katkı çubuğu ve kaynak etiketleriyle (`veri sayfası`, `kullanıcı`, `varsayım` / `datasheet`, `user`, `assumption`) gösterir ve tek tıkla ayrıntılı bütçeye geçer.
  - **Optimizasyon & UQ (`#tab-optuq`)**: `#uqBudgetCard` dört dedektör sonucu (`Enerji FWHM`, `LCE`, `CTR`, `Algılama Verimi`) için düzenlenebilir girdi belirsizliği tablosu, dağılım seçimi (`Normal`, `Düzgün`, `Üçgen`), kaynak etiketi (`belirtilmedi → varsayım`), `değer ± 1σ` + `%68/%95 CI` kartları, Sobol sıralı yatay katkı çubuk grafiği (`#canvasUqBudgetBars`) ve kaynak denetim şeridi sunar (TR/EN destekli).
- Analitik doğrulama testleri: `cargo test -p df-opt --test uncertainty_budget` (`y = a*x + b` ve iki değişkenli toplamlar için kapalı-form varyans, Sobol sıralaması, kaynak etiketleri ve 4 dedektör sonucu).
