# DetForge Studio — Doğrulama Kanıtı (`docs/VALIDATION.md`)

Bu belge, DetForge Studio'nun güncel kod tabanı üzerinde (`fix/validation-2026-12`, **2026-12-22**) **canlı olarak yeniden koşturulan** tüm doğrulama ve karşılaştırma sonuçlarını tek bir şeffaf tabloda toplar.

## İlkeler ve Terminoloji

1. **Tekrarlanabilirlik:** Tüm sonuçlar tek komutla yeniden üretilir: `python validation/run_all.py` (makine-okunur özet: [`validation/results/run_all_summary.json`](../validation/results/run_all_summary.json)). Gerekli harici veri seti veya araç eksik olduğunda koşucu `PASS` yerine **`NOT_EVALUATED`** yazar; bilinen FAIL listesi (`c_sipm_noise_open_data`, `d_cs137_resolution`, `h_shielding_build_up`) dışında herhangi bir beklenmeyen `FAIL` veya `ERROR` oluşursa çıkış kodu **`1`** (sıfır değil) olur.
2. **Önceden sabitlenen ölçütler:** Kabul ölçütleri çalıştırma öncesinde [`validation/PRE_REGISTERED_CRITERIA.md`](../validation/PRE_REGISTERED_CRITERIA.md) ve `validation/benchmarks/<id>/benchmark.json` dosyalarına kilitlenmiştir. Sonuç görüldükten sonra değişen her parametre veya sınır açıkça **post-hoc** / **sonradan sıkılaştırıldı** olarak işaretlenir ve ilk sonuç tabloda korunur.
3. **FAIL gizlenmez:** Başarısız testler tolerans gevşetilerek veya silinerek geçirilmez; tablonun en üstünde açıkça raporlanır.
4. **Sınıf ayrımı:**
   - **ölçüm:** Gerçek laboratuvar / açık deneysel ölçüm verisiyle karşılaştırma.
   - **kod karşılaştırması:** Geant4 11.2.2, ngspice-42 veya KiCad CLI gibi bağımsız referans yazılımlarla karşılaştırma.
   - **analitik / sentetik:** Kapalı form fizik/matematik bağıntısı veya sentetik veri üzerinde doğrulama (gerçek dedektör doğrulaması olarak sunulmaz).
5. **Dış veri setleri:** Yeniden dağıtım kısıtı veya boyutu nedeniyle büyük veri setleri (`data/RealSurface2.2/`, `validation/data/`, `calibration/datasets/`, `calibration/derived/`) git deposuna konulmaz; indirme betikleri (`scripts/fetch_*.py`) SHA-256 doğrulaması ile sağlanır.

## Ölçüm Donanımı ve Ortam (`2026-12-22`)

- **İşlemci:** 11th Gen Intel Core i5-11400H @ 2.70 GHz (6 fiziksel çekirdek, 12 mantıksal iş parçacığı)
- **İşletim Sistemi / Araçlar:** Windows 11 + WSL2 Ubuntu (Geant4 11.2.2, ngspice-42, CERN ROOT 6.36.14), KiCad CLI 10.0.7, `rustc 1.100.1`, Python 3.13.15

---

## 1. Ana Doğrulama Tablosu (FAIL / Post-hoc Üstte)

| Test | Referans (DOI / Kaynak) | Referans Türü | Önceden Sabitlenen Ölçüt | Sonuç ± Belirsizlik | Durum | Tekrar Komutu |
|---|---|---|---|---|---|---|
| `c_sipm_noise_open_data` (SiPM DCR(T)) | FleX-RAY Panagopoulos 2024 ([`10.5281/zenodo.10639136`](https://doi.org/10.5281/zenodo.10639136), CC-BY-4.0) | ölçüm | Birincil iki tabloda `χ²/ndf ≤ 3.0` | `S13360-1375CS` Keysight: `DCR(25 °C)=89.99 kcps`, `T₂=7.542 K`, **`χ²/ndf=18.50`** (Rust log-LM `18.26`, maks sapma `%5.73`); `S13360-3075CS` Keysight: `DCR(25 °C)=182.59 kcps`, `T₂=13.359 K`, **`χ²/ndf=698.88`** (Rust `726.28`, maks sapma `%17.85`). Tektronix çapraz kontrol: `χ²/ndf=73.45`. | **FAIL** (bilinen FAIL) | `python validation/run_all.py --only c_sipm_noise_open_data` |
| `d_cs137_resolution` (BGO Cs-137 FWHM) | NNVT N2014 PMT + BGO 5³ mm³ ([`10.5281/zenodo.23512976`](https://zenodo.org/records/23512976), CC-BY-4.0) | ölçüm | `\|FWHM_sim − FWHM_meas\| ≤ 1.0 pp` (ölçülen `15.3 ± 0.1 %`) | **Önceden kayıtlı kör koşu (`LCE=0.65`):** `11.24 %` (`Δ = −4.06 pp`, `R²=0.9898`) → **FAIL**. **Post-hoc Fresnel/TIR (`LCE=0.30`):** `15.70 %` (`Δ = +0.40 pp`, `R²=0.9902`, `286 p.e.`) → **PASS (post-hoc)** | **FAIL (bilinen FAIL — kör `LCE=0.65`) / PASS (post-hoc `LCE=0.30`)** | `python validation/run_all.py --only d_cs137_resolution` |
| `h_shielding_build_up` (Geniş demet build-up) | Geant4 11.2.2 + US AEC NYO-3075 ([`10.2172/4394676`](https://doi.org/10.2172/4394676), Public Domain) | kod karşılaştırması / analitik | `h1` `\|ln T + d\|/d ≤ 0.02`; `h2` NYO-3075 `≤ %15`; `h3` `B ≥ 1−3σ` ve monoton | **Arşiv `option4` (`g4_runs.json`):** `h1 = 0.02894` (**FAIL**), **`h2`: 8/48 nokta `%15`'i aşıyor** (maks **`+44.05%`**, `W, 0.5 MeV, 7 mfp`; tam liste §2.1), `h3 PASS`. **Canlı 15 kombinasyon Livermore (60 nokta, `300k`/`1M`):** `h1` maks `0.01174` (`0/45` aşım, PASS), **`h2`: 7/60 nokta `%15`'i aşıyor** (maks **`+38.34%`**, `Pb, 0.5 MeV, 7 mfp`; `Water 0.5 MeV 7 mfp` sınırda `−15.00%`; tam liste §2.1), `h3 PASS`. **Tek nokta kontrolü (`Pb 2.0 MeV` Livermore, `200k`/`300k`):** `h1 = 0.00619`, `h2 = %14.56`. | **FAIL** (bilinen FAIL) | `python validation/run_all.py --only h_shielding_build_up` |
| `stage3_jrc_pu_czt` (JRC Pu CdZnTe ham spektrum) | JRC Pu CdZnTe ([`10.2905/JRC.VB9VP18`](https://doi.org/10.2905/JRC.VB9VP18), CC-BY-4.0) | ölçüm | Ham spektrum tepe konumu/biçimi analizi | **ERİŞİLEMEDİ** (`2026-12-22`): Tüm AB JRC veri portalları `temporary-unavailability-services_en` ("temporarily unavailable until 4 January") sayfasına yönlendirdi. Sentetik veri ikame edilmedi. | **ERİŞİLEMEDİ** | `python scripts/fetch_jrc_czt.py` |
| `stage3_li_2008_czt` (Li 2008 CZT `L/p` en-boy oranı) | Li et al. 2008 (`arXiv:0811.3201` Tablo 1; `20×20 mm²` CZT, NCI-ASIC `1.5 keV` FWHM) | ölçüm | 4 piksel adımı/kalınlık konfigürasyonunda katot 662 keV çözünürlük eğilimi (`L/p = 2.00 → 4.00`) | 4 nokta yan yana (§2.3): `0.5 cm/2.5 mm` sim **`%0.65`** vs ölç **`%1.53`** (`min %1.28`); `0.5 cm/1.8 mm` **`%0.54`** vs **`%1.08`**; `0.75 cm/2.5 mm` **`%0.55`** vs **`%0.92`** (`min %0.73`); `1.0 cm/2.5 mm` **`%0.46`** vs **`%0.79`** (`min %0.61`). Simülasyon ölçümden `%40–58` daha dar. | **eğilim uyumlu, mutlak değer uyumsuz** | `cargo test --release -p df-multiphysics lucchetta_2022_redlen_czt_benchmark_and_li_2008_aspect_ratio_trend -- --nocapture` |
| `stage2_xcom_semiconductors` (Yarı iletken μ(E)) | NIST XCOM SRD 8 ([`10.18434/T48G6X`](https://doi.org/10.18434/T48G6X)) + PDG 2024 CZT (`ρ=5.760 g/cm³`) | analitik (NIST referans) | Si, HPGe, GaAs, CdTe, CZT için `59.5/122/356/511/661.7/1332 keV`'de `μ_tot, μ_pe, μ_comp` farkı `< %2.0`; K-kenarı geçişi yok | 5 malzeme × 6 enerji × 3 süreçte tüm sapmalar `< %2.0` (CZT 662 keV `μ_tot`: eski hatalı güç yasası `1.70 /cm` → NIST XCOM PCHIP **`0.4312 /cm`**). K-kenarı süreksizlik koruması geçti. | **PASS** | `cargo test --release -p df-multiphysics nist_xcom` |
| `stage3_czt_3d_fem_mc` (3B Pikselli CZT `Φ_w` + Lucchetta 2022) | Bağımsız 3B Fourier (`0.080373`, kayıtlı ref `0.0807`) + Lucchetta 2022 (`arXiv:2204.00475`) | analitik + ölçüm | **Kayıtlı `Φ_w` ölçütü:** `\|Φ_w − 0.0807\| ≤ 0.006` (**`≤ %7.5`**; önceki rapordaki `≤ %2.5` **sonradan sıkılaştırıldı**) ve "monoton yakınsama". **Lucchetta:** Redlen `20×20×15 mm³` (−2500 V, 662 keV, DOI) `FWHM ≤ %3.0` (`czt_3d.rs` sınırı `3.0`'a sıkılaştırıldı). | **`Φ_w` (`n=10/15/20`):** `0.08241 / 0.07882 / 0.08103` → **hata genliği azalıyor** (`%2.54 → %1.93 → %0.82` vs `0.080373`), **ancak `Φ_w` değeri salınıyor** (§2.4); `CCE = 82.81±0.58%`, `FWHM = 4.94±0.25 keV`. **Lucchetta önceden kayıtlı tarama (`ENC = 200–350 e-`, 4 koşu):** DOI **`%0.50–0.76`** (`3.33–5.06 keV`, tam tablo §2.2). **Post-hoc, gürültü makaleden (`15.4 keV` pedestal / `ENC=1409.5 e-`):** ham `%4.52` → DOI **`%2.72`** (`18.02 keV` vs ölçülen `~%2.8`; varyansın `%73.0`'ü makaledeki `15.4 keV` elektronik gürültüden gelir). | **PASS** (`Φ_w` değerde salınımlı; Lucchetta `2.72%` **post-hoc, gürültü makaleden**) | `python validation/run_all.py --only stage3_czt_3d_fem_mc` |
| `stage4_optics_realsurface` (Optik yüzey + RealSurface 2.2 DAVIS) | Geant4 11.2.2 `RealSurface2.2` (`G4OpBoundaryProcess::DielectricLUTDAVIS`, Roncali/Cherry ref.) | kod karşılaştırması | Foton korunumu tam; `step_limit_lost < %1`; 4 yüzey/ortam kombinasyonunda Geant4 11.2.2 `LUTDAVIS` LCE farkı `≤ %10` (veri yoksa `NOT_EVALUATED`) | Korunum `det+abs+esc+lost == emitted`; varsayılan Teflon 540/2000 "lost" tamamen `pde_missed` (`step_limit_lost = 0`, `%0.00`). Geant4 11.2.2 `LUTDAVIS` (`3×3×20 mm³` LYSO, 20k foton, `PDE=1`): PolishedESR/gres **`+4.11%`**, RoughTeflon/gres **`+1.06%`**, PolishedESR/hava **`+2.34%`**, RoughTeflon/hava **`−1.85%`**. | **PASS** | `python validation/run_all.py --only stage4_optics_realsurface` |
| `stage5_ej299_psd` (Ham nötron/gama PSD dalga formları) | Liu et al. EJ299-33 plastik sintilatör ([`10.5281/zenodo.7754573`](https://doi.org/10.5281/zenodo.7754573), `arXiv:2305.18242`, CC-BY-4.0) | ölçüm | Yayımlanan CC `FoM = 1.328536` (`pre_peak=10, tail=27..90 ns`, `~1.6 MeVee`) ile fark `≤ %10.0` (1000 bootstrap %95 GA) | Derlenmiş Rust `df-neutron` (`14 404` ham darbe, `baseline=0`): `separation_fom = 1.2939` (`%95 GA [1.2721, 1.3172]`, **`−2.60%`**); çift-Gauss fit `FoM = 1.3160` (`%95 GA [1.2804, 1.3531]`, **`−0.95%`**). `baseline=10`: `1.4503` / `1.4770`. (Not: **EJ299-33**, EJ-309 değildir.) | **PASS** | `python validation/validate_stage5.py` |
| `stage5_ne213a_ej305_psd` (NE 213A & EJ-305 işlenmiş PSD) | NE 213A / EJ-305 ([`10.5281/zenodo.6611420`](https://doi.org/10.5281/zenodo.6611420), CC-BY-4.0) | ölçüm (işlenmiş histogram) | İşlenmiş `.npy` doğrulaması + 14 dilimde bootstrap %95 GA (EJ-309 olarak etiketlenmez) | 4 arşiv işlenmiş TOF-etiketli `.npy` histogramı doğrulandı (ham dalga formu değil). NE 213A `1.5–5.0 MeV`: `FoM = 0.833–0.852`; EJ-305 `250–1500 keVee`: `FoM = 0.540 ± 0.003 → 0.792 ± 0.007`. | **PASS** | `python validation/validate_stage5.py` |
| `stage5_ortec_chn_real` (Gerçek ORTEC `.Chn` okuyucu) | Rio de Janeiro INAA toprakları, ORTEC DSPEC-PRO ([`10.5281/zenodo.25331567`](https://doi.org/10.5281/zenodo.25331567), CC-BY-4.0) | ölçüm (ikili `.Chn`) | Gerçek açık lisanslı `.Chn` dosyalarının canlı süre, kanal sayısı ve kalibrasyon ile hatasız okunması | **`22/22`** gerçek 16 384-kanallı ORTEC DSPEC-PRO `.Chn` dosyası canlı `/api/spectro` ile okundu (düzeltme öncesi `0/22` reddediliyordu). Canlı süre (`1800–259 200 s`), `-102` kalibrasyon (`0.0689 + 0.148553·ch keV`) ve gerçek pikler (`846.61 keV` ⁵⁶Mn, `94.73 keV` ¹⁶⁵Dy) yakalandı. | **PASS** | `python validation/validate_stage5.py` |
| `stage5_kicad_cli_drc` (Gerçek KiCad CLI DRC) | KiCad CLI `10.0.7` (`kicad-cli pcb drc`) | kod karşılaştırması | `exit=0`, `0` DRC hatası, `0` bağlantısız net (`2layer` ve `4layer`) | `2layer` ve `4layer`: `exit=0`, **`0` hata**, **`0` bağlantısız**, `0 silk_over_copper` (öncesi `3`), `0 silk_overlap` (öncesi `13`), yalnızca beklenen `16` kütüphane dışı `lib_footprint_issues` uyarısı. | **PASS** | `python validation/validate_stage5.py` |
| `a_lod0_vs_g4` (LOD-0 taşıma vs Geant4) | Geant4 11.2.2 (`validation/g4_lyso_*.csv`, 12 ref + 8 holdout + şekil/kaynak/Compton) | kod karşılaştırması | Etkileşim & tam enerji farkı `≤ 1.5 pp` (holdout dahil); Compton `<100 keV ≤ 1.55 pp`, ort. `≤ 3.95 keV` | Ref (12): maks `\|Δ\|` etk. **`0.976 pp`**, tam enerji **`0.910 pp`**; Holdout (8): etk. **`1.114 pp`**, tam enerji **`0.780 pp`**; şekil/kaynak ve canlı G4 Compton histogram testi geçti (`3/3`). | **PASS** | `python validation/run_all.py --only a_lod0_vs_g4` |
| `b_speed_accuracy` (Hız–doğruluk, 100k) | Canlı WSL2 Geant4 11.2.2 `df-g4-runner` (`i5-11400H`, `1` thread G4 vs `1` ve `12` thread LOD-0) | kod karşılaştırması | Hızlanma `≥ 100×` (çoklu iş parçacığı duvar süresi), `\|Δ\| ≤ 1.5 pp` | **Tek iş parçacığı (`RAYON_NUM_THREADS=1` vs `1` thread G4):** LOD-0 **`0.101 s`** (`1.012 µs/olay`, taşıma `0.028 s`) vs G4 **`3.199 s`** (`31.988 µs/olay`, taşıma `3.149 s`) → **`31.67×` duvar** (**`112.46×` taşıma**). **12 iş parçacığı (`12` vs `1` thread G4):** LOD-0 **`0.027 s`** (`0.273 µs/olay`, taşıma `0.006 s`) → **`118.48×` duvar** (**`524.83×` taşıma**). `Δ` etk. `−1.120 pp`, tam enerji `+0.138 pp`, fotopik `−0.021%`. | **PASS** | `python validation/run_all.py --only b_speed_accuracy` |
| `e_ctr_lyso` (LYSO 511 keV CTR) | Yakymenko et al. 2025 ([`10.26565/2312-4334-2025-4-71`](https://doi.org/10.26565/2312-4334-2025-4-71), [`10.5281/zenodo.21915527`](https://doi.org/10.5281/zenodo.21915527), CC-BY-4.0 / CC0) | ölçüm | `\|CTR_sim − CTR_meas\| / CTR_meas ≤ %15.0` (ölçülen `226.86 ps FWHM`, `N=735`) | Canlı LOD-0 (`25k` olay, `2×2×3 mm³` LYSO + `AFBR-S4N44P014M` @ 39 V): LE **`230.3 ps`** (`+1.52%`), CFD **`236.7 ps`** (`+4.34%`). | **PASS** | `python validation/run_all.py --only e_ctr_lyso` |
| `f_fem_convergence` (3B P1 FEM L2 yakınsama) | Kapalı form koaksiyel, uzay yükü, Robin ısı çubuğu | analitik | En ince ağda L2 yakınsama mertebesi `≥ 1.8` | `electrostatics_coaxial` **`1.9907`**, `electrostatics_space_charge` **`2.0000`**, `heat_rod_source_convection` **`1.9987`** (540k / 384 / 196k tetra). | **PASS** | `python validation/run_all.py --only f_fem_convergence` |
| `g_shielding_narrow_beam` (Dar demet zırhlama) | NIST SRD 126 ([`10.18434/T4D01F`](https://doi.org/10.18434/T4D01F), Public Domain; 7 malzeme) | analitik (NIST referans) | Izgara/geçirgenlik `≤ 0.005`; PCHIP LOO `≤ 0.05` | `6/6` zırhlama + NIST doğrulama testi güncel kodda geçti (PCHIP LOO `≤ 0.022`). | **PASS** | `python validation/run_all.py --only g_shielding_narrow_beam` |
| `i_dead_time_pileup` (Ölü zaman & yığılma) | Kapalı form MC + PTB/INRIM ID220 SPAD ([`10.5281/zenodo.4483256`](https://doi.org/10.5281/zenodo.4483256), CC-BY-4.0) | ölçüm + analitik | i1–i3 MC `≤ %1`; i4 57 nokta (`τ=20.31 µs`) canlı süre RMS `≤ %5`, OLS `≤ %5` | `4/4` test güncel kodda geçti (i4 canlı PTB/INRIM SPAD verisi dahil). | **PASS** | `python validation/run_all.py --only i_dead_time_pileup` |
| `j_line_library_ensdf` (Gama/X-ışını çizgileri) | IAEA LiveChart / NNDC ENSDF (`lines_ensdf.csv`, 7 nüklid) | analitik (ENSDF referans) | Enerji & şiddet toleransları `benchmark.json` içinde | `line_library_matches_ensdf` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only j_line_library_ensdf` |
| `k_currie_mda_mc` (Currie L_C/L_D/MDA) | Currie (1968) analitik + Poisson MC | analitik / sentetik | `k1–k8` tüm toleranslar (`sideband_gap_bins=6` ile yan bant sapması `≤ 10`) | Tüm `spectroscopy_mc_tests` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only k_currie_mda_mc` |
| `l_cosmic_muon_flux_pdg` (Deniz seviyesi müon akısı) | PDG 2024 Cosmic Rays (`I₀ = 0.42 cm⁻² min⁻¹ sr⁻¹`) | analitik (PDG referans) | Akı, `cos³θ` örnekleme ve yatay levha oranları | `cosmic_muon_flux_matches_pdg` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only l_cosmic_muon_flux_pdg` |
| `m_accidental_coincidence_mc` (Rastlantısal koinsidans) | Bağımsız Poisson MC (`2τR₁R₂`, `3τ²R₁R₂R₃`) | analitik / sentetik | 2-lü ve 3-lü hızlar MC ile `≤ 3σ` | `accidental_coincidences_match_poisson_mc` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only m_accidental_coincidence_mc` |
| `n_highland_mcs_g4` (Bethe–Molière MCS vs Geant4) | Geant4 11.2.2 (`g4_runs.json`, 5 malzeme × 3 p × 4 kalınlık = 60 nokta) | kod karşılaştırması | 60/60 noktada `≤ %11.0` (`moliere_bethe_muon_theta0_mrad_with_loss`) | `moliere_bethe_with_loss_rerun_r3_passes_all_60` güncel kodda `60/60` geçti. | **PASS** | `python validation/run_all.py --only n_highland_mcs_g4` |
| `o_poca_phantom` (Müon PoCA fantom) | Sentetik Pb/Fe küp fantom (12 000 müon, 6 tohum) | sentetik | `o1–o4` CNR ve konum ölçütleri | `poca_phantom_tests` (`2/2`) güncel kodda geçti. | **PASS** | `python validation/run_all.py --only o_poca_phantom` |
| `p_hecht_ramo_fem` (Hecht CCE + Shockley–Ramo FEM) | Analitik Hecht/Ramo + PPR düğümsel alan geri kazanımı (sentetik COMSOL ızgarası) | analitik / sentetik | Elektrot yüzü `Ez ≤ 0.01`, `dCCE ≤ 0.005`, PPR `p3/p5` | `hecht_fem_tests` (`3/3`, `p3_p5_nodal_ppr_r3` dahil) güncel kodda geçti. | **PASS** | `python validation/run_all.py --only p_hecht_ramo_fem` |
| `q_tia_daq_bridge` (TIA kapalı form + ngspice-42 + DAQ) | Kapalı form + canlı WSL `ngspice-42` + sentetik DAQ akışı | kod karşılaştırması / sentetik | Davranışsal TIA vs kapalı form `≤ %0.1`, vs `ngspice-42 ≤ %2.0` (`ngspice` yoksa `NOT_EVALUATED`) | `tia_tests`, `q3_tests` (canlı `ngspice-wsl2`, maks pik sapması `%0.032`, şekil `%0.042`) ve `hardware_bridge_tests` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only q_tia_daq_bridge` |
| `r_diagnostics_thresholds` (6-noktalı Fizik Denetimi) | Belgelendirilmiş eşikler + Geant4 `> %20` momentum kaybı (60 nokta) | analitik + kod karşılaştırması | Tüm 6 denetim + 60/60 momentum kaybı uyarısı | `df-orchestrator` + `momentum_loss_warning_matches_geant4` güncel kodda geçti. | **PASS** | `python validation/run_all.py --only r_diagnostics_thresholds` |
| `s_pcb_parasitics_tia` (PCB parazitik & TIA, `s1–s10`) | Hammerstad–Jensen, Cohn–Wadell, Johnson–Graham, Pi/Tee SPICE | analitik / sentetik | `s1–s10` kapalı form ve devre ölçütleri | `10/10` test güncel kodda geçti. | **PASS** | `python validation/run_all.py --only s_pcb_parasitics_tia` |
| `t_optics_lod15` (Optik LOD-1.5, `t1–t3`) | Snell/Fresnel/Beer-Lambert (`t1`) + Geant4 11.2.2 optik `3×3×20 mm³` LYSO (`t2`, 84 255 foton) + hız (`t3`) | analitik + kod karşılaştırması | `t1` analitik; `t2` LCE `≤ 0.05`, varış `≤ %10`; `t3 ≥ 100k foton/s` | `t1 PASS`; `t2` LCE **`0.3466`** vs G4 `0.3266` (`\|Δ\|=0.0200`), varış **`41.45`** vs `41.51 ns` (`%0.14`); `t3` **`5.68 M foton/s`** (`287×`). | **PASS** | `python validation/run_all.py --only t_optics_lod15` |
| `u_daq_dsp_tdc` (DAQ/DSP/TDC, `u1–u4`) | IEEE ADC SNR/ENOB (`u1`), `#5` N2014 488 gerçek BGO 1 GS/s dalga formu (`u2`), dCFD/CRLB (`u3`), müon M-of-N (`u4`) | ölçüm (`u2`) + analitik | `u1` SINAD/ENOB, `u2` gerçek BGO BD düşüşü, `u3` walk/CRLB, `u4` tetik verimi | Canlı `result.json` `PASS`: `u1` SINAD `0.183 dB`, ENOB `0.030 bit`; `u2` gerçek BGO dalga formları PASS; `u3` dCFD walk `0.0 ps`, CRLB `3.01–3.13`; `u4` `\|Δ\| 0.0024`. | **PASS** | `python validation/run_all.py --only u_daq_dsp_tdc` |
| `v_opt_uq` (Bayesçi Optimizasyon & Sobol UQ) | Branin, Hartmann-6D, Ishigami kapalı form, LOD-0 LYSO+SiPM+TIA Pareto | analitik / sentetik | Regret, Sobol `≤ 0.02`, Pareto `2..200`, CI95 yarı-genişlik `≤ 0.5` | Branin regret **`0.00744`**, Hartmann-6D **`0.2403`**, Ishigami Sobol maks hata **`4.14e-5`**, güncel S14160-3015PS ile Pareto **`8` nokta**, CTR CI95 **`0.225`**, R CI95 **`0.0254`**. | **PASS** | `python validation/run_all.py --only v_opt_uq` |
| `w_radiation_aging` (SiPM radyasyon hasarı & tavlama) | Hamburg ZFDM 18553 (`w1a`, CC-BY-4.0) + EIC S14_3015 120 °C (`w1b`, `arXiv:2503.14622`, [`10.5281/zenodo.14520936`](https://doi.org/10.5281/zenodo.14520936)) + 5-yıllık senaryo (`w3`) | ölçüm (`w1a/w1b`) + analitik (`w3`) | `w1a` `χ²/ndf ≤ 5.0`; `w1b` `χ²/ndf ≤ 25.0`, `τ` hata `≤ 0.50`; `w3` analitik | **`w1a` PASS** (`χ²/ndf = 2.285`), **`w1b` PASS** (`V=40.0 V`, 27 dosya, `χ²/ndf = 5.131`, `τ = 259.9 h`, göreli hata `0.1355`), **`w3` PASS**. Not: **`w2`** (ışınım sonrası sintilatör CSV) kamuya açık veri yok → `ÖLÇÜLMEDİ (blocked)`. | **PASS (`w1a, w1b, w3`)** / `w2 BLOCKED` | `python validation/run_all.py --only w_radiation_aging` |
| `x_imaging_recon` (PET/Compton/PoCA rekonstrüksiyon) | Shepp–Logan / nokta kaynak (`x1`), kapalı form Compton ARM (`x2`), PoCA Pb küp (`x3`) | analitik / sentetik | `x1` FWHM `≤ 3.0 bin`, aktivite `≤ %3`; `x2` ARM farkı `≤ %5`; `x3` kontrast `≥ 2.0` | **`x1` PASS** (FWHM `1.00–2.37 bin`, aktivite hatası `0.0013%–1.85%`); **`x2` PASS** (ARM `0.2371` vs `0.2384 rad`, fark **`%0.54`**); **`x3` PASS** (PoCA kontrast **`34.15`**). | **PASS** | `python validation/run_all.py --only x_imaging_recon` |
| `y_neutron_psd` (Nötron termalizasyon, Bonner, sentetik PSD, ToF) | Analitik yaş-difüzyon & eşit-kütleli MC (`y1`), sentetik EJ-309/CLYC (`y2`), ToF kinematiği (`y3`) | analitik / sentetik | `y1 ≤ 0.05`, `y2 FoM ≥ 2.0`, sızıntı `≤ 1e-3`, `y3 ≤ 0.01` | `y1` termalizasyon **`0.01272`**, Bonner 2"–12" monoton (`0.045→3.305 MeV`); `y2` sentetik min FoM **`6.205`**, sızıntı `0.0`; `y3` ToF rel FWHM **`3.41e-4`**, enerji hatası **`1.06e-3`**. (Gerçek ölçüm için yukarıda `stage5_ej299_psd`.) | **PASS** | `python validation/run_all.py --only y_neutron_psd` |
| `z_spectro_nuclide_id` (Bayesçi izotop ID, Hypermet, N42.42) | Sentetik 6 nüklid × 40 deneme (`z1`), Co-60+Cs-137+Eu-152 (`z2`), ANSI N42.42 (`z3`) | sentetik | `z1` duyarlılık `≥ 0.95`, FP `≤ 0.02`; `z2` alan hatası `≤ 0.03`; `z3` özdeş + 5/5 ret | `z1` **`236/240 = 0.9833`**, FP **`0.0`**; `z2` maks alan hatası **`0.00089`** (`%0.089`); `z3` özdeş + `5/5` bozuk XML reddi. (Gerçek HPGe `.Chn` için yukarıda `stage5_ortec_chn_real`.) | **PASS** | `python validation/run_all.py --only z_spectro_nuclide_id` |

---

## 2. Ayrıntılı Karşılaştırma Tabloları ve Sınırlılıklar

### 2.1 `h_shielding_build_up` — `FAIL` Ayrıntısı (Arşiv `option4` + Canlı 15 Kombinasyon Livermore)

Genel durum **`FAIL`**'dir.

**A) Arşiv `option4` (`validation/benchmarks/h_shielding_build_up/g4_runs.json`, 12 kombinasyon × 4 derinlik = 48 nokta):**
- `h1` (dar demet): `0.02894 > 0.02` → **`FAIL`**.
- `h2` (NYO-3075 `B_r` vs `build_up_analytic`): **48 noktanın 8'i `%15` sınırını aşıyor** (maks **`+44.05%`**, `W, 0.5 MeV, 7 mfp`) → **`FAIL`**:

| # | Malzeme | Enerji (MeV) | Derinlik (mfp) | Simülasyon `B` (`option4`) | NYO-3075 `B_r` | Göreli Fark |
|---|---|---|---|---|---|---|
| 1 | `W` | `0.5` | `7` | `3.2268 ± 0.0306` | `2.240` (Tablo 7.124) | **`+44.05%`** |
| 2 | `Pb` | `0.5` | `7` | `2.7259 ± 0.0437` | `2.000` (Tablo 7.126) | **`+36.29%`** |
| 3 | `W` | `0.5` | `4` | `2.2477 ± 0.0098` | `1.840` (Tablo 7.124) | **`+22.16%`** |
| 4 | `Pb` | `1.0` | `7` | `3.6234 ± 0.0356` | `3.020` (Tablo 7.126) | **`+19.98%`** |
| 5 | `W` | `2.0` | `7` | `4.8637 ± 0.0456` | `4.090` (Tablo 7.124) | **`+18.92%`** |
| 6 | `W` | `1.0` | `7` | `4.3043 ± 0.0468` | `3.620` (Tablo 7.124) | **`+18.90%`** |
| 7 | `Pb` | `2.0` | `7` | `4.3194 ± 0.0396` | `3.660` (Tablo 7.126) | **`+18.02%`** |
| 8 | `Pb` | `0.5` | `4` | `1.9921 ± 0.0072` | `1.690` (Tablo 7.126) | **`+17.88%`** |

**B) Tek nokta kontrolü (`Pb 2.0 MeV` canlı WSL Geant4 11.2.2 Livermore, `200k` slab / `300k` sphere):**
- `h1` maks `0.00619 ≤ 0.02`, `h2` maks `%14.56 ≤ %15` (yalnızca tek kombinasyon; tam 15 kombinasyonun yerine geçmez).

**C) Tam 15 kombinasyon canlı WSL Geant4 11.2.2 Livermore (`Water, Al, Fe, W, Pb` × `0.5, 1.0, 2.0 MeV`, `300k` slab / `1M` sphere, `seed=20261208`, özet: [`livermore_15_summary.json`](../validation/benchmarks/h_shielding_build_up/livermore_15_summary.json)):**
- **`h1` (45 nokta):** maks `0.01174 ≤ 0.02` (`0/45` aşım) → **`PASS`**.
- **`h3` (`B ≥ 1 − 3σ` ve monoton):** `0` ihlal → **`PASS`**.
- **`h2` (60 nokta vs NYO-3075):** **60 noktanın 7'si `%15` sınırını aşıyor** (maks **`+38.34%`**, `Pb, 0.5 MeV, 7 mfp`; ayrıca `Water, 0.5 MeV, 7 mfp` sınırda `−15.00%`) → **`FAIL`** (genel Livermore sonucu: **`FAIL`**):

| # | Malzeme | Enerji (MeV) | Derinlik (mfp) | Canlı `B` (Livermore `1M`) | NYO-3075 `B_r` | Göreli Fark |
|---|---|---|---|---|---|---|
| 1 | `Pb` | `0.5` | `7` | `2.7669 ± 0.0691` | `2.000` (Tablo 7.126) | **`+38.34%`** |
| 2 | `W` | `0.5` | `7` | `3.0849 ± 0.0735` | `2.240` (Tablo 7.124) | **`+37.72%`** |
| 3 | `W` | `0.5` | `4` | `2.2310 ± 0.0100` | `1.840` (Tablo 7.124) | **`+21.25%`** |
| 4 | `Pb` | `1.0` | `7` | `3.6566 ± 0.0661` | `3.020` (Tablo 7.126) | **`+21.08%`** |
| 5 | `Pb` | `0.5` | `4` | `2.0135 ± 0.0076` | `1.690` (Tablo 7.126) | **`+19.14%`** |
| 6 | `W` | `2.0` | `7` | `4.7924 ± 0.0752` | `4.090` (Tablo 7.124) | **`+17.17%`** |
| 7 | `W` | `1.0` | `7` | `4.2129 ± 0.0747` | `3.620` (Tablo 7.124) | **`+16.38%`** |

*Olası neden (sınanmadı — `runners/g4-runner/src/bench_buildup.cpp`):* `mu_g4` (`satır 326–328`) analitik payda `exp(−μ_g4 r)` içine Rayleigh (`Rayl`) kesitini dahil ederken küre modunda Rayleigh saçılan fotonlar akıda tutulur (`satır 193`) ve `SetFluo(true)` (`satır 102`) K-kabuğu floresans X-ışınlarını (`W ~59 keV`, `Pb ~75 keV`) etkinleştirir; oysa Goldstein & Wilkins (NYO-3075, 1954) hem uyumlu (Rayleigh) saçılmayı hem K-floresansı hariç tutar. Bu nedenle yüksek-Z derin penetrasyonda (`W`, `Pb`, `4–7 mfp`) hem `option4` hem `livermore` sistematik olarak `%16–38` yüksek `build_up_analytic` üretir.

### 2.2 Lucchetta 2022 (`arXiv:2204.00475`) — Önceden Kayıtlı Tarama + Post-hoc Pedestal

Redlen CdZnTe (`20×20×15 mm³`, 8×8 piksel, `2.25 mm` pad, `2.45 mm` adım, `−2500 V`, katot 661.657 keV; `czt_3d.rs` test sınırı önceden kayıtlı **`≤ %3.0`** değerine sıkılaştırıldı):

| Koşu Türü | Parametreler (`τ_e`, `τ_h`, `ENC`) | Ham `R` (`FWHM`) | DOI `R` (`FWHM`) | Ölçüt (`≤ %3.0`) |
|---|---|---|---|---|
| **Önceden kayıtlı** (`PRE_REGISTERED_CRITERIA.md`) | `τ_e=3 µs, τ_h=0.5 µs, ENC=200 e-` | `%2.37` (`13.75 keV`) | **`%0.72`** (`4.78 keV`) | PASS |
| **Önceden kayıtlı** (`PRE_REGISTERED_CRITERIA.md`) | `τ_e=5 µs, τ_h=0.5 µs, ENC=200 e-` | `%1.57` (`9.41 keV`) | **`%0.61`** (`4.00 keV`) | PASS |
| **Önceden kayıtlı** (`PRE_REGISTERED_CRITERIA.md`) | `τ_e=10 µs, τ_h=0.5 µs, ENC=200 e-` | `%3.08` (`19.08 keV`) | **`%0.50`** (`3.33 keV`) | PASS |
| **Önceden kayıtlı** (`PRE_REGISTERED_CRITERIA.md`) | `τ_e=10 µs, τ_h=1.0 µs, ENC=350 e-` | `%3.42` (`21.28 keV`) | **`%0.76`** (`5.06 keV`) | PASS |
| **Post-hoc, gürültü makaleden** (`15.4 keV` pedestal) | `τ_e=10 µs, τ_h=1.0 µs, ENC=1409.5 e-` | `%4.52` (`27.89 keV`) | **`%2.72`** (`18.02 keV`) | PASS (**post-hoc**) |

*Önemli not:* Makaleden alınan `15.4 keV` elektronik pedestal gürültüsü tek başına `%2.33` (`15.4 / 661.66 keV`) eder ve toplam `%2.72` (`18.02 keV`) çözünürlüğün kare-toplam varyansının **`%73.0`**'ünü (`(15.4 / 18.02)²`) oluşturur; kalan intrinsik/taşıma+Fano+difüzyon katkısı `9.36 keV` (`%1.41`)'dir. Dolayısıyla `%2.72` değerinin ölçülen `~%2.8` değerine yakınlığı ağırlıklı olarak makaleden girilen elektronik gürültüden kaynaklanır ve **post-hoc, gürültü makaleden** olarak sınıflandırılır.

### 2.3 Li 2008 (`arXiv:0811.3201` Tablo 1) — **eğilim uyumlu, mutlak değer uyumsuz**

`20×20 mm²` CZT, NCI-ASIC `1.5 keV` FWHM (`ENC = 137 e-`), katot 662 keV, DOI-düzeltilmiş:

| Dedektör (Li 2008 Tablo 1) | `L/p` | `Φ_w(mid)` | Simülasyon Ham `R` | Simülasyon DOI `R` | Ölçülen Ort. `R` (Min) |
|---|---|---|---|---|---|
| `0.5 cm`, `2.5 mm` adım (`-1100 V`, Orbotech) | `2.00` | `0.1164` | `%0.90` | **`%0.65`** | **`%1.53`** (`%1.28`) |
| `0.5 cm`, `1.8 mm` adım (`-2000 V`, eVProd) | `2.78` | `0.0826` | `%0.73` | **`%0.54`** | **`%1.08`** |
| `0.75 cm`, `2.5 mm` adım (`-2000 V`, Orbotech) | `3.00` | `0.0628` | `%0.99` | **`%0.55`** | **`%0.92`** (`%0.73`) |
| `1.0 cm`, `2.5 mm` adım (`-1800 V`, eVProd) | `4.00` | `0.0385` | `%0.79` | **`%0.46`** | **`%0.79`** (`%0.61`) |

*Olası uyumsuzluk nedenleri (simülasyon ölçülen ortalamadan `%40–58` daha dar):*
1. **Tekdüze kristal varsayımı:** Gerçek CZT kristallerinde (özellikle 2008 nesli Orbotech/eVProd) uzamsal tuzaklama homojensizliği, tane sınırları ve Te inklüzyonları ek pik genişlemesine yol açar; model tekdüze `(μ, τ)` kullanır.
2. **İdeal DOI düzeltmesi ve tek-piksel seçimi:** Gerçek deneyde katot sinyali gürültüsü, balistik eksiklik ve piksel arası boşluk (inter-pixel gap) yüzey yükü birikimi bulunur; simülasyon paylaşımlı olayları ve ideal katot/anot oranını temiz biçimde ayırır.
3. **Elektronik/kaçak akım ve ağ çözünürlüğü:** Sabit `1.5 keV` elektronik tabanına eklenen kaçak akım atış gürültüsü, şekillendirici balistik eksikliği ve `12³` FEM ağının kaba ayrıklaştırması mutlak FWHM farkına katkıda bulunur.

### 2.4 `Φ_w` Ağ Yakınsaması Notu (`10×10×5 mm³`, `2×2 mm²` piksel, `z = 2.5 mm`)

- Bağımsız 3B Fourier referansı (`25×25` mod): `0.080373` (önceden kayıtlı yuvarlanmış hedef `0.0807`, ölçüt **`|Φ_w − 0.0807| ≤ 0.006` → `≤ %7.5`** ve "monoton yakınsama").
- Ağ sonuçları: `n=10`: `0.08241` (`+2.54%` vs `0.080373`), `n=15`: `0.07882` (`−1.93%`), `n=20`: `0.08103` (`+0.82%`).
- **Açık beyan:** Hata büyüklüğü (`|ΔΦ_w|`) 3B Fourier referansına göre monoton azalırken (`%2.54 → %1.93 → %0.82`), **`Φ_w` değerinin kendisi tek/çift ağ yerleşimine bağlı olarak referans etrafında salınmaktadır** (`0.08241 → 0.07882 → 0.08103`). Ayrıca önceki `VALIDATION.md` tablosunda yazılan `≤ %2.5` sınırı önceden kayıtlı **`≤ %7.5`** ölçütünden **sonradan sıkılaştırılmıştır**.

---

## 3. Giderilen Tarihsel Çelişkiler

1. **Hızlanma çelişkisi (`29×` vs `124.95×`) — tek ve çoklu iş parçacığı birlikte:** Eski `v1.0.0` `VALIDATION.md` belgesinde §2/§3.2 tek-iş-parçacıklı `29×` (`1.01 µs/olay`) ve §1/§9 çoklu-iş-parçacıklı `124.95×` (`0.223 µs/olay`) oranlarını iş parçacığı sayısını ayırmadan karışık veriyordu. **Güncel kodda aynı donanımda (`i5-11400H`, Windows 11 + WSL2 Geant4 11.2.2, `100 000` birincil, boş önbellek, 5 koşu medyanı) birlikte ölçülen oranlar:**
   - **Tek iş parçacığı (`RAYON_NUM_THREADS=1` vs `1` thread Geant4):** LOD-0 `0.101 s` (`1.012 µs/olay`, taşıma `0.028 s`) vs Geant4 `3.199 s` (`31.988 µs/olay`, taşıma `3.149 s`) → **`31.67×` duvar hızlanması** (taşıma **`112.46×`**).
   - **12 iş parçacığı (`12` thread LOD-0 vs `1` thread Geant4):** LOD-0 `0.027 s` (`0.273 µs/olay`, taşıma `0.006 s`) vs Geant4 `3.199 s` → **`118.48×` duvar hızlanması** (taşıma **`524.83×`**).
   *(Her iki oran her yerde birlikte raporlanır; çoklu iş parçacığı oranı tek iş parçacığı oranı olmadan tek başına verilmez.)*
2. **`AUDIT.md` vs `VALIDATION.md` (`w_radiation_aging` ve `x_imaging_recon`):** Eski `AUDIT.md` matrisinde bu iki benchmark ara dönemdeki `FAIL`/`BLOCKED` durumlarını taşıyordu; güncel kodda canlı yeniden koşu her ikisinin de geçtiğini doğruladı (`w1a χ²/ndf=2.285`, `w1b χ²/ndf=5.131`, `w3 PASS`, `w2` hâlâ açık veri olmadığı için `BLOCKED`; `x1` FBP/OSEM PASS, `x2` ARM `%0.54 ≤ %5` PASS, `x3` PoCA `34.15` PASS).
3. **`d_cs137_resolution` post-hoc etiketi:** İlk koşuda kullanılan genel `LCE = 0.65` varsayımı `%11.24` (`Δ = −4.06 pp`, **FAIL**) vermiştir. BGO'nun yüksek kırılma indisi (`n = 2.15`) için sonradan seçilen `LCE = 0.30` ile elde edilen `%15.70` (`Δ = +0.40 pp` vs ölçülen `%15.3 ± 0.1`) sonucu kör tahmin değil, açıkça **post-hoc** olarak kayıtlıdır.
4. **`c_sipm_noise_open_data` FAIL kök nedeni:** `S13360-1375CS` Keysight verisinde noktadan noktaya pürüzlülük (`%2.42`) yalnızca istatistiksel pencere hatasının (`%0.59`) 4 katıdır (`σ_T ≈ 0.32 K` raporlanmamış sıcaklık belirsizliğine eşdeğer); hiçbir düzgün eğri `χ²/ndf ≤ 3.0` veremez. `S13360-3075CS` verisinde buna ek olarak sabit gerilimde `V_br(T)` kayması ve `0/−5/−10 °C` basamak artefaktı vardır (`χ²/ndf = 698.88`). Ölçüt gevşetilmemiş, **FAIL** korunmuştur.
