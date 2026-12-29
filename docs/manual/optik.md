# Optik foton izleme — `df-optics` (LOD-1.5, 0.12.0)

> Fizik modelleri, Analitik LUT / Geant4 RealSurface 2.2 DAVIS LUT biçimi ve tam sınır listesi için: `docs/manual/optik-lod15.md`.
> Çalışan LCE/zamanlama örneği: `cargo run -p df-optics --example lyso_lce_timing`.

`df-optics`, Geant4 gerektirmeden hızlı 3B optik foton izleme motorudur (ray-tracing).
Çekirdek API: `Medium` (ortam), `SurfaceConfig`/`SurfaceFinish` (yüzey modeli),
`BoxGeometry`/`CylinderGeometry` (geometri), `SurfaceInteractionCalculator` (Fresnel) ve `Photon`
(sabit adımlı foton). Çalışan örnek: `crates/df-optics/examples/lyso_photon_propagation.rs`
(`cargo run -p df-optics --example lyso_photon_propagation`), birim testleri: `crates/df-optics/src/tests.rs`.

> **Durum:** `df-optics` motoru, `df-server` optik API'si (`POST /api/optics`,
> `/api/optics/compare`) ve UI sekmesi bağlıdır. Benchmark `t_optics_lod15` `t1`, `t2` (Geant4 11.2.2 optik LCE/varış) ve `t3` (`366×`) **PASS**
> (yakında yayımlanacak doğrulama makalesi. Yüzey modelleri birim testlerle sınanmıştır (`t2` tüm kutu LCE doğrulaması dahil).

## Yüzey modeli karşılıkları

| Model | Enum | Fizik | Doğrulama durumu |
|---|---|---|---|
| Polished | `SurfaceFinish::Polished` | Fresnel R_s/R_p ortalaması + Snell kırılma + TIR | Birim test (izotropik ortalama, serbest yüzey) |
| Ground (UNIFIED) | `SurfaceFinish::Ground { sigma_alpha_rad }` | Mikro-faset Gauss σ_α açı dağılımı, difüz yansıma | Yalnız birim test; Geant4 UNIFIED ile karşılaştırma ÖLÇÜLMEDİ |
| Lambertian | `SurfaceFinish::Lambertian` | Kosinus (cos θ) difüz yansıma | Yalnız birim test |
| ESR (Vikuiti) | `SurfaceFinish::ESR { reflectivity }` | Sabit yansıma olasılığı; dışı absorbsiyon | Yalnız birim test |
| Analytic Angular LUT | `SurfaceFinish::AnalyticLut { profile }` | Analitik Fresnel/PTFE açısal CSV (`analytic_polished_esr`, `analytic_rough_teflon` Lambertian bileşenli) | Birim test (gerçek DAVIS ölçümü değildir) |
| RealSurface 2.2 DAVIS LUT | `SurfaceFinish::RealSurfaceDavis { surface, data_dir }` | Gerçek Geant4 RealSurface 2.2 `*_LUTR.z` + `*_LUT.z` (`PolishedESR`, `RoughTeflon`, …; LSO/LYSO) | Geant4 11.2.2 `LUTDAVIS` kod karşılaştırması |

## Ortamlar (`common_media`)

| Ortam | n | Abs. uzunluk | Rayleigh | Verim (foton/MeV) | Bozunma |
|---|---|---|---|---|---|
| LYSO:Ce | 1.82 | 420 000 µm | 200 000 µm | 32 000 | 40 ns |
| BGO | 2.15 | 300 000 µm | 100 000 µm | 8 200 | 300 ns |
| NaI(Tl) | 1.66 | 300 000 µm | 150 000 µm | 38 000 | 230 ns |
| EJ-200 | 1.58 | 3 800 000 µm | 500 000 µm | 10 000 | 4.2 ns |

Değerler kütüphane nominal değerleridir; dedektör doğrulaması karşılaştırması ÖLÇÜLMEDİ.

## Bilinen sınırlar

- `Photon::propagate` tek başına çağrıldığında vakum ışık hızını kullanır (1 mm ≈ 3.336 ps); buna karşın
  tam sürücü `sim::simulate` her adıma `(n − 1) · vakum` gecikmesini ekler (toplam `n · vakum`, bkz. `optik-lod15.md` §1.4).
  CTR/varış-zamanı çalışması için doğrudan `Photon::propagate` yerine `sim::simulate` kullanın.
- `check_absorption` üstel toplam yol olasılığını her çağrıda yeniden türetir; adım başına
  bernoulli örnekleimi ile eşdeğerdir, fakat absorpsiyon uzunluğu ≤ 0 ise foton hiç absorbedolmaz.
- Yalnız Box ve Cylinder geometrisi vardır; STL/küresel/tor geometrisi optik tarafta yok
  (mesh STL dönüşümü `df-cad` içindedir, optik ray-tracing ile bağlı değildir).
- ESR'nin "absorb" dalı yansımayan ışığı tamamen yutar; gerçek Vikuiti'nin açıya bağlı
  yansıma eğrisi modellenmez.
- Eski `SurfaceFinish::LutDavis` adı geriye dönük uyumluluk için uyarı vererek analitik tabloya yönlenir; gerçek Geant4 RealSurface 2.2 DAVIS verisi için `SurfaceFinish::RealSurfaceDavis` ve `python scripts/fetch_realsurface.py` kullanılır (veri yoksa sessiz yedekleme yapılmaz).
- Rayleigh saçılması yalnız kesit fonksiyonu (`rayleigh_cross_section`, ~1/λ⁴) olarak vardır;
  foton izinde saçılma olayı uygulanmaz.
- Spektral emission (`scintillation_spectrum`) sabit bant örneklemesidir; wavelength-dependent
  absorpsiyon/yansıma interpolasyonu yoktur (`absorption_length` dalga boyunu yok sayar).

## Ne yaptığınızda hangi test?

- Yüzey, geometri ve benchmark testleri: `cargo test -p df-optics` (birim testleri + `t_optics_lod15_benchmark`).
- Örnek programlar: `cargo run -p df-optics --example lyso_lce_timing` ve `cargo run -p df-optics --example lyso_photon_propagation`.
