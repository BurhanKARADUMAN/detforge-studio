# DetForge Studio — Kullanıcı Kılavuzu İndeksi (E0–E11, v1.1.0)

Bu dizin DetForge Studio içindeki tüm fizik ve mühendislik motorlarının (**E0–E11** ve **Yerel Asistan**) Türkçe kullanıcı kılavuzlarını, çalışan örneklerini ve bilinen sınırlarını toplar.

- **İlk On Dakika Kılavuzu (yeni kullanıcılar için):** [`docs/manual/ilk-on-dakika.md`](ilk-on-dakika.md) (örnek proje açma, çalıştırma, sentetik ölçüm yükleme, karşılaştırma, belirsizlik bütçesi, rapor dışa aktarma ve sık yapılan beş hata).
- **English User Manual:** [`docs/manual/en/README.md`](en/README.md) ([First Ten Minutes](en/first-ten-minutes.md), Getting Started, NIST Library, Optics, Interactive PCB, 3D FEM Pixelated CZT, Real Lab-Data Uploads, Compare My Measurement, Optimization & UQ, Uncertainty Budget, Python SDK).

- Doğrulama sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır; açık benchmark ve ham kalibrasyon veri setleri bu açık kaynak sürümde dağıtılmaz (bkz. `scripts/fetch_and_calibrate.py`).
- Motor bazlı kodda zorlanan girdi sınırları ve çalıştırılabilir denetim tablosu: [`motor-sinirlari.md`](motor-sinirlari.md).

---

## 1. E0–E11 Motor Özeti

| Motor | Crate(ler) & Kılavuz(lar) | Amaç | Çalışan Örnek |
|---|---|---|---|
| **E0** Çekirdek Taşıma, Sensör, SPICE & Analiz | `df-engine-lod0`, `df-g4-bridge`, `df-spice-bridge`, `df-coinc-engine`, `df-academic`, `df-analysis`, `df-calib` · [`motor-sinirlari.md`](motor-sinirlari.md), [`sensor-modeli.md`](sensor-modeli.md), [`diagnostics.md`](diagnostics.md), [`veri-bicimi.md`](veri-bicimi.md), [`analiz.md`](analiz.md), [`kalibrasyon.md`](kalibrasyon.md), [`olcum-karsilastirma.md`](olcum-karsilastirma.md) | Hızlı analitik gama taşıma (LOD-0) ve Geant4 (LOD-1/2), SiPM/PMT sensör + LE/CFD zamanlama, davranışsal/ngspice TIA, NIST zırhlama, ölü zaman/yığılma, Currie MDA, müon tomografisi/koinsidans, koşu arşivi, Python/ROOT analiz, açık veri kalibrasyonu ve kullanıcı ölçümü karşılaştırma | `df-studio run examples/lyso_sipm_tia.dfproj.json --lod 0 --spice behavioral --archive`; `examples/bgo_n2014_cs137.dfproj.json`; `examples/lyso_2x2x3_afbr_ctr.dfproj.json` |
| **E1** Yerleşik FEM Multiphysics & Shockley–Ramo | `df-fem`, `df-field-bridge`, `df-multiphysics` · [`fem.md`](fem.md) | P1 tetrahedron + IC(0)-PCG çözücüyle elektrostatik (alan + ağırlık potansiyeli → Shockley–Ramo), kararlı/geçici ısı iletimi (→ SiPM `V_br(T)` kuplajı) ve doğrusal elastisite | `df-studio fem examples/fem_cdte_detector.dfproj.json`; `df-studio run examples/fem_sipm_heating.dfproj.json --lod 0` |
| **E2** PCB Tasarım Motoru | `df-pcb` · **[`pcb-editor.md`](pcb-editor.md) (editör kılavuzu)**, **[`pcb-simulasyon.md`](pcb-simulasyon.md) (kart simülasyonu)**, [`pcb.md`](pcb.md), [`pcb-footprints.md`](pcb-footprints.md), [`pcb-placement.md`](pcb-placement.md), [`pcb-yonlendirme.md`](pcb-yonlendirme.md), [`pcb-drc.md`](pcb-drc.md), [`pcb-parasitics.md`](pcb-parasitics.md), [`pcb-gerber.md`](pcb-gerber.md) | Şematik ↔ SPICE netlist, SMD/SiPM ayak izi + KiCad `.kicad_mod`, kart/katman yığını, yerleşim, 2+ katman A*/Lee yönlendirme, sürekli-geometri DRC, R/L/C parazitik çıkarım, DC/ısıl/güç-ağacı/SiPM/öneri kart simülasyonu ve Gerber/Excellon/SVG üretimi | `cargo run -p df-pcb --example tia_parasitics`; `cargo run -p df-pcb --example tia_thermal`; `cargo run -p df-pcb --example tia_to_gerber`; `examples/pcb_tia_board.dfproj.json` |
| **E3** 3B CAD Tasarım Motoru | `df-cad`, `df-cad-bridge`, `ui/cad3d.js` · [`cad.md`](cad.md) | Watertight 2-manifold ilkel katılar, 3B afin dönüşümler, ağ CSG boolean, parametrik özellik ağacı (`extrude`, `revolve`, `chamfer`, `pattern`), STL/GDML çıktısı, montaj ve WebGL1 görüntüleyici | `examples/cad/collimator_housing.dfcad.json`; `examples/cad/scintillator_array_housing.dfcad_tree.json`; `df-studio assembly examples/assembly_example.dfproj.json` |
| **E4** Optik Işın İzleme (LOD-1.5) | `df-optics` · [`optik-lod15.md`](optik-lod15.md), [`optik.md`](optik.md) | Geant4 ve GPU gerektirmeden kristal içi 3B optik foton izleme (Fresnel/TIR, ground UNIFIED, Lambertian, ESR, Davis LUT), LCE ve ilk-foton varış zamanı histogramı | `cargo run --release -p df-optics --example lyso_lce_timing`; `POST /api/optics` |
| **E5** DAQ / ADC / FPGA DSP / TDC | `df-daq` · [`daq-dsp.md`](daq-dsp.md), [`daq-adc.md`](daq-adc.md), [`daq-tdc.md`](daq-tdc.md) | Analog TIA/SPICE çıktısından ADC sayısallaştırma, FPGA DSP şekillendirme (BLR, trapezoid, CR-RC^n, dCFD/LED, PUR) ve TDC + M-of-N/veto tetik zinciri | `cargo run -p df-daq --example daq_muon_trigger`; `POST /api/daq` |
| **E6** Tasarım Optimizasyonu & UQ | `df-opt` · [`optimizasyon-uq.md`](optimizasyon-uq.md), [`belirsizlik-butcesi.md`](belirsizlik-butcesi.md) | Bayesian optimizasyon (LHS + GP), Monte Carlo UQ, Sobol küresel duyarlılık & belirsizlik bütçesi ve çok-amaçlı Pareto cephesi | `cargo run -p df-opt --example pareto_uq_demo`; `POST /api/opt`; `POST /api/uncertainty-budget` |
| **E7** Radyasyon Hasarı & Yaşlanma | `df-radiation` (+ `df-optics`) · [`radyasyon-yaslanma.md`](radyasyon-yaslanma.md) | 1 MeV `n_eq` NIEL ölçekleme, SiPM `ΔDCR`/`ΔV_bd`/`PDE` + Arrhenius tavlama, sintilatör renk merkezi kararması ve EOL eşik izleme | `cargo run -p df-radiation --example aging_5yr_lyso_sipm`; `POST /api/radiation` |
| **E8** Görüntüleme & Rekonstrüksiyon | `df-imaging` · [`goruntuleme.md`](goruntuleme.md) | 2B paralel-demet FBP, OSEM/MLEM, Compton kamera LM-MLEM ve 3B müon saçılım tomografisi | `POST /api/imaging` |
| **E9** Nötron & PSD | `df-neutron` · [`notron-psd.md`](notron-psd.md) | 2B darbe şekli ayırımı (`Q_tail/Q_total` vs enerji), FoM hesaplayıcı ve moderatör kalınlık tarayıcı | `POST /api/neutron` |
| **E10** İleri Spektroskopi & N42.42 | `df-spectro` · [`ileri-spektroskopi.md`](ileri-spektroskopi.md) | Savitzky–Golay/Hypermet EMG pik uyumu, izotop kütüphanesi & Bayesçi tanıma, Currie MDA, yaklaşık `H*(10)` ve ANSI N42.42 XML içe/dışa aktarma | `POST /api/spectro` |
| **E11** Toplu Koşu, Şema Göçü & Python SDK | `df-cli` (`batch`), `df-schema` (`migrate`), `python/detforge-py` · [`python-sdk.md`](python-sdk.md) | `df-studio batch` matris koşucusu (`--resume`), `.dfproj.json` şema göçü, PyO3 Python paketi (`detforge`) ve HTTP istemcisi | `df-studio batch --help`; `python/detforge-py/` |

---

## 2. Destek Belgeleri

| Belge | Kapsam |
|---|---|
| [`asistan.md`](asistan.md) | **Yerel Asistan:** Okapi BM25 belge araması, geri döngü (`127.0.0.1:11434`) yerel Ollama köprüsü ve Rehberli Başlangıç sihirbazı |
| [`dosya-turleri.md`](dosya-turleri.md) | Yükleme yolunda kabul edilen ve HTTP 400 ile reddedilen dosya uzantıları (`GET /api/file-types`) |
| [`motor-sinirlari.md`](motor-sinirlari.md) | E0–E11 motorlarının kodda zorlanan girdi sınırları, önerilen ayarlar ve çalıştırılabilir örnek tablosu |
| [`veri-bicimi.md`](veri-bicimi.md) | `runs/<run_id>/` (`detforge.run/v1`) atomik koşu arşivi, CSV şemaları ve rapor dışa aktarımı |
| [`analiz.md`](analiz.md) | WSL Python (`detforge`) ve C++/ROOT (`detforge.h`) analiz motoru, şablonlar ve güvenlik sınırları |
| [`kalibrasyon.md`](kalibrasyon.md) | Açık ölçüm verisi kapısı (`Dataset::gate()`), fit yöntemleri ve tek seferlik holdout kilidi |
| [`olcum-karsilastirma.md`](olcum-karsilastirma.md) | **Ölçümümü karşılaştır:** adım adım kullanım, normalizasyon/χ²/KS formülleri, ayar/sınama SHA-256 sızıntı denetimi, JSON/HTML rapor, sınırlar ve güvenilmeyecek durumlar |
| [`belirsizlik-butcesi.md`](belirsizlik-butcesi.md) | **Belirsizlik bütçesi:** istatistik + Sobol sıralı parametre ayrışımı, kaynak etiketleri (`veri sayfası`/`kullanıcı`/`varsayım`), formüller, sınırlar ve güvenilmeyecek durumlar |
| [`diagnostics.md`](diagnostics.md) | Gerçek zamanlı 6 noktalı Fizik Denetimi eşikleri ve tomografi momentum kaybı uyarısı |
| [`donanim-koprusu.md`](donanim-koprusu.md) | Canlı STM32/seri DAQ akışı ve osiloskop CSV içe aktarma köprüsü |

---

## 3. Sunucu ve Hızlı Başlatma Notu

- Web arayüzü: `./target/release/df-studio serve --port 7878` (`http://127.0.0.1:7878`).
- Komut satırı aracı: `./target/release/df-studio --help`.
