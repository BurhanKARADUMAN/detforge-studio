# Görüntüleme ve tomografik rekonstrüksiyon — `df-imaging`

> Çalışan örnek: `cargo run -p df-imaging --example pet_osem_phantom`.
> Sunucu API'si: `POST /api/imaging` (`df-server`, varsayılan port `8787`, `--port` ile değiştirilebilir). UI sekmesi: **Görüntüleme**.
> Validation against published open detector data is in progress; results will be reported in an upcoming paper.

`df-imaging`, Geant4 gerektirmeden analit/iteratif görüntü rekonstrüksiyon motorudur.
Üç mod vardır (alan `mode`):

| Mod | Motor | Giriş | Çıktı |
|---|---|---|---|
| `fbp2d` | Filtrelenmiş Back-Projection (Ram-Lak / Shepp-Logan / Hann) | sinogram | n×n görüntü |
| `osem2d` | OSEM veya MLEM iteratif (MLTR/sinogram eşleştirmeli) | forward-projected veri | n×n görüntü |
| `muon3d` | Muon saçılım tomografisi (Highland θ₀, PoCA tepe bulma) | sentetik müon izleri | n×n×n yoğunluk küpü |

2D modlarda ground-truth phantom (`shepp_logan_2d`) ve sinogram sunucu tarafında sentetik
üretilir; `metrics.psnr_db` ve `metrics.ssim` truth'a karşı raporlanır. `muon3d` modunda
PSNR/SSIM **Null**'dır (referans phantom yok — uydurulmaz).

## API sözleşmesi (`POST /api/imaging`)

İstek alanları (hepsi opsiyonel, `Default`'lı): `mode`, `n` (2D için 8–256, muon3d için 8–40),
`n_angles` (2–360), `filter` (`ramlak|shepp_logan|hann`), `method` (`mlem|osem`),
`iterations` (1–200), `n_subsets` (yalnız OSEM, >1 ise `n_angles * n` ışın sayısını böler), `voxel_mm` (0.5–50),
`muon_momentum_mev_c` (100–1e6), `tracks` (1–20 000), `seed`.
Hata sözleşmesi diğer API'lerle aynıdır: `400` bozuk gövde, `422` doğrulama hatası (`df_core::error_body`).

## UI kontrolleri

- **Mod / n / açı sayısı / filtre / iterasyon / alt-küme / seed** — ortak araç çubuğu.
- **Voxel (mm) / momentum (MeV/c) / iz sayısı** — yalnız `muon3d` modunda görünür.
- **Renk skalası** (viridis/grayscale/jet), **eksen** (XY/XZ/YZ — yalnız 3B), **kesit kaydırıcı**.
- **Profiller** paneli satır/sütun ortalaması çizgilerini çizer; **PNG/CSV** dışa aktarma
  (CSV, o anki kesitin `row,col,value` biçiminde long-format dosyasıdır).

## Benchmark durumu (`x_imaging_recon`)

Kaynak: not included in the public release (see scripts/fetch_and_calibrate.py) (yakında yayımlanacak doğrulama makalesi; ölçütler koşudan önce sabitlendi, gevşetilmedi):

| Alt Test | Durum | Ölçülen Sonuç (Kabul Ölçütü) |
|---|---|---|
| `x1` FBP / OSEM FWHM & aktivite korunumu | **PASS** | FWHM: Ram-Lak `1.39`, Shepp-Logan `1.48`, Hann `2.37`, OSEM `1.00` bin (**PASS** `≤ 3.0`); aktivite bağıl hatası: FBP `%1.73`–`%1.85`, OSEM `1.32e-5` (**PASS** `≤ 0.03`) |
| `x2` Compton ARM FWHM | **PASS** | Ölçülen `0.2371 rad` vs analitik `0.2384 rad`, bağıl fark `%0.54` (**PASS** `≤ %5`, kinematik `cos θ < -1` koruması sonrası; önceki `%6.76` FAIL kaydı korundu) |
| `x3` Müon PoCA kontrastı | **PASS** | Kontrast oranı `34.2` (**PASS** `≥ 2.0`) |

## Bilinen sınırlar

- FBP yalnız parallel-beam geometride (`ParallelBeamGeometry::uniform`) çalışır; fan-beam yoktur.
- `muon3d` çözünürlüğü `n ≤ 40` voxel ile sınırlıdır (yoğunluk matrisi n³; API 256³'e izin vermez).
- Highland θ₀ tek saçılım yaklaşımıdır; çok saçılımlı izler ve hacim içi saçılım spekülosu modellenmez.
- OSEM/MLEM için seyrek CSR paralel-demet sistem matrisi (`system_matrix_sparse`) kullanılır (`system_matrix_dense` geriye dönük uyumluluk için korunur); `128×128` 180 açı 30 iterasyonda ~18 MiB RAM (~389 ms, 61,8× hızlanma), `256×256` 360 açıda OOM olmadan (~2,27 s) çalışır; zayıflama (attenuation) düzeltmesi yoktur.
- `POST /api/imaging` `muon3d` modunda `n` alanı belirtilmezse otomatik olarak `24` (2B modlarda `64`) seçilir.
- Renk skalası min–max'a göre otomatik normalize edilir; mutlak yoğunluk ölçeği gösterilmez.
