const $ = (id) => document.getElementById(id);
// fem.js / cad3d.js (separate modules) read the current project and trigger 3D redraws
window.dfGetProject = () => project;
window.dfGetAppState = () => appState;
window.dfGetCurrentLang = () => currentLang;
window.dfActivateTab = (tabName) => activateTab(tabName);
window.dfSelectTreeNode = (nodeId) => {
  selectedNode = nodeId;
  document.querySelector(".workbench")?.classList.remove("inspector-collapsed");
  renderTree();
  renderInspector();
};
window.dfDraw3D = () => draw3D();
// fem.js empty state: "add a FEM block" attaches a physics block to the open project
window.dfSetPhysics = (physics) => {
  if (!project) return false;
  project.physics = physics;
  renderInspector();
  return true;
};

const AUTHOR_SIGNATURE = "DetForge Studio · Burhan Karaduman";
let showPlotWatermarks = false;
let suppressWatermarkForExport = false;
console.info(`%c ${AUTHOR_SIGNATURE} `, "background:#0284c7;color:#fff;font-weight:bold;padding:3px 8px;border-radius:4px;");

const I18N = {
  tr: {
    dropTitle: "Herhangi Bir Dosyayı Buraya Bırakın",
    dropSub: ".dfproj.json · .stl (CAD) · .lib/.cir (SPICE) · COMSOL .txt/.csv · .asc · .mph · .root · tüm dosyalar",
    lblProject: "Proje",
    lblFidelity: "Doğruluk",
    optAuto: "Oto (Uyarlamalı)",
    optLod0: "LOD-0 (Hızlı Rust MC)",
    optLod1: "LOD-1 (Geant4 + SPICE)",
    optLod2: "LOD-2 (Geant4 Optik + SPICE)",
    optSpiceAuto: "Oto",
    optBehavioral: "Davranışsal (LOD-0)",
    btnRun: "▶ Çalışmayı Hesapla",
    btnRunning: "⏳ Hesaplanıyor...",
    btnImportAny: "+ Dosya Ekle",
    btnExport: "Dışa Aktar .dfproj",
    btnExportLatex: "LaTeX (.tex)",
    btnExportBundle: "📦 Deney Paketi (.dfbundle.zip)",
    btnNewWizard: "✨ + Yeni Deney Sihirbazı",
    btnSaveProject: "💾 Projeyi Kaydet / Farklı Kaydet",
    ttlRecent: "Son projeler",
    lblGallery: "Galeri",
    ttlGallery: "Hazır örnekler (tek tıkla çalışır)",
    btnGalleryRun: "▶ Örneği çalıştır",
    galleryBlockedTag: "ENGELLİ",
    galleryLoadErr: "Galeri yüklenemedi",
    ttlUndo: "Geri al (Ctrl+Z)",
    ttlRedo: "Yinele (Ctrl+Y)",
    ttlDiag: "Hata bildir: yerel tanılama ZIP'i oluşturur (hiçbir şey gönderilmez)",
    msgDiagOk: "Tanılama paketi oluşturuldu: {file}\nHiçbir şey gönderilmedi; dosya yerelde kalır.",
    msgDiagErr: "Tanılama paketi oluşturulamadı: ",
    btnOpenAddComp: "+ Yeni Bileşen (Katalog)",
    lblRunHistory: "Koşu Geçmişi (A/B/C):",
    btnClearHistory: "Temizle",
    wizardTitle: "Yeni Deney Sihirbazı",
    lblWizTemplate: "Deney Şablonu",
    wizGamma: "Gamma Spektrometre (Cs-137 · 661.7 keV)",
    wizPet: "TOF-PET Çift Foton (Na-22 · LYSO + SiPM)",
    wizMuon: "Kozmik Müon Hodoskopu (EJ-200 + NNVT N2014 PMT)",
    wizSemi: "Yarı İletken / X-Işını (Am-241 · 59.5 keV)",
    wizShield: "Zırhlama & Yüksek Enerji (Co-60 · 1173 / 1332 keV)",
    lblWizName: "Çalışma Adı",
    lblWizFile: "Dosya Adı (.dfproj.json)",
    lblWizEvents: "Olay Sayısı (N)",
    chkWizSaveDisk: "Diske kaydet (library/user_projects)",
    btnCreateWizard: "▶ Oluştur & Çalıştır",
    saveProjTitle: "Projeyi Kaydet / Farklı Kaydet",
    lblSaveProjName: "Proje Başlığı",
    lblSaveProjFile: "Dosya Adı (.dfproj.json)",
    saveProjHint: "library/user_projects/ klasörüne kaydedilir ve üstteki Proje menüsüne eklenir.",
    btnConfirmSaveProj: "💾 Kaydet",
    addCompTitle: "Kataloğa Yeni Bileşen Ekle (.dfcomp)",
    lblCompPresets: "Hızlı Şablon:",
    lblCompCat: "Kategori",
    optCatScint: "Sintilatör (Kristal / Plastik)",
    lblCompPeakNm: "Tepe Dalga Boyu (nm)",
    lblCompVendor: "Üretici (Vendor)",
    lblCompPart: "Model (Part Number)",
    lblCompDesc: "Açıklama / Datasheet Referansı",
    chkCompAssignNow: "Aktif projeye hemen ata",
    btnConfirmAddComp: "+ Kataloğa Kaydet",
    shieldCardTitle: "Zırhlama & Kolimatör Katmanları (Kaynak → Dedektör)",
    btnAddShield: "+ Zırh / Kolimatör Ekle",
    shieldEmptyHint: "Katman yok (zırhsız doğrudan ışın). Pb, W, Cu, Al, Fe, HDPE, Su veya Beton ekleyin.",
    lblShieldMat: "Malzeme",
    lblShieldThick: "Kalınlık (mm)",
    lblShieldAper: "Açıklık Ø (mm)",
    metricShieldTx: "Beer-Lambert İletim",
    metricShieldBuildup: "Geniş-Demet Build-Up (B)",
    metricShieldHvl: "HVL / TVL (1. Katman)",
    metricShieldStack: "Zırh Yığını & Yoğunluk",
    metricShieldMfp: "Optik Derinlik (MFP)",
    deadTimePanelTitle: "Yüksek Hız Sayım Verimi & Ölü Zaman Eğrisi (Gerçek n vs Gözlenen m)",
    lblDtModel: "Ölü Zaman",
    optDtNone: "Yok (İdeal)",
    optDtNonPar: "Non-Paralyzable",
    optDtPar: "Paralyzable",
    lblDtActMbq: "Aktivite (MBq)",
    lblDtDistMm: "Mesafe d (mm)",
    btnApplyDeadTime: "▶ Yüksek Hız Hesapla",
    lgDtNonPar: "Non-Paralyzable m=n/(1+nτ)",
    lgDtPar: "Paralyzable m=n·e⁻ⁿᵗ",
    lgDtLoss: "Ölü Zaman Kaybı (%)",
    lgDtOp: "Çalışma Noktası",
    metricDtTrueObs: "Gerçek n → Gözlenen m",
    metricDtLoss: "Ölü Zaman Kaybı",
    metricDtPileup: "Darbe Yığılması (Pile-Up)",
    metricDtLimits: "Asimptot 1/τ & Tepe 1/(eτ)",
    specToolkitTitle: "Spektroskopi Analiz Araçları: Arkaplan Çıkarma · Çok-Pik Kalibrasyon · ROI & Currie MDA",
    btnStoreBgRun: "📌 Arkaplan Olarak Sakla",
    btnClearBgRun: "Arkaplanı Sil",
    lblCalibOrder: "Kalibrasyon",
    optCalibLin: "Doğrusal (a₀+a₁V)",
    optCalibQuad: "Kuadratik (a₀+a₁V+a₂V²)",
    btnAutoPickPeaks: "⚡ Pikleri Bul",
    btnRunSpecAnalyze: "▶ ROI & MDA Analiz Et",
    lblIsoMixTitle: "Çoklu İzotop Karışımı (Ağırlıklı)",
    btnAddIsoMix: "+ İzotop Ekle",
    diagTitle: "🩺 Gerçek Zamanlı Fizik Denetimi",
    diagBadgeOk: "🩺 Fizik Denetimi: OK (6/6)",
    diagBadgeWarn: "🩺 Fizik Denetimi:",
    diagRecPrefix: "Öneri:",
    btnCompareTable: "📊 Tablo",
    labScanTitle: "🧪 Laboratuvar Kalibrasyon Protokolü (EC): HV Plato & Eşik Taraması",
    optLabHv: "HV Çalışma Platosu (HV_V, rate_hz)",
    optLabTh: "İntegral Eşik Taraması (V_th_mV, rate_hz)",
    btnDemoTh: "Demo Eşik",
    btnUploadCsv: "📂 CSV Yükle",
    btnRunLabScan: "▶ Analiz Et (EC)",
    btnApplyLabHv: "✓ HV'yi Projeye Uygula",
    labScanPlotTitle: "HV Plato / İntegral-Diferansiyel Tarama (EC)",
    labScanCsvHint: "CSV: HV_V, rate_hz, err_hz veya threshold_mV, rate_hz (yalnızca EC gerçek ölçüm)",   
    btnSolid3d: "Katı Gölgeli",
    btnWire3d: "Tel Kafes",
    lgExp: "Deneysel Veri",
    btnExpUpload: "+ Lab CSV",
    btnExpDemo: "Demo Lab",
    btnClear: "Temizle",
    lblMcaMarkers: "Pik Etiketleri",
    budgetTitle: "Enerji Çözünürlüğü Varyans Bütçesi (R² Ayrıştırması)",
    paneModelBuilder: "Model Oluşturucu",
    paneStages: "Boru Hattı Aşamaları (DAG Önbellek)",
    stagesHint: "Boru hattını çalıştırmak için <b>Çalışmayı Hesapla</b>'ya tıklayın.",
    tab3d: "3B Geometri & İzler",
    tabSpice: "SPICE & Netlist",
    tabMca: "MCA Spektroskopi",
    tabField: "COMSOL & Ramo",
    tabSweep: "Parametrik Tarama",
    tabCoinc: "Çakışma & TOF",
    tabChain: "SPICE Zinciri",
    tabSuite: "Motorlar · 3B MCA",
    tabCalib: "Kalibrasyon (EC)",
    tabHw: "Donanım Köprüsü",
    tabFem: "FEM Fiziği",
    tabOptics: "Optik (LOD-1.5)",
    ttlTabOptics: "Optik ışın izleme (LOD-1.5): kristal + sargı yüzeyi + SiPM; LCE, varış histogramı ve yüzey karşılaştırması",
    ttlOpticsGrease: "Dedektör yüzeyinde indeks eşleştirmeli optik yağ",
    ttlOpticsDetector: "+Z yüzeyinde SiPM/PMT dedektörü",
    opticsLblCrystal: "Kristal",
    opticsLblFinish: "Sargı Yüzeyi",
    opticsLblArray: "SiPM Dizisi",
    opticsLblLut: "Açısal LUT",
    opticsArrayTitle: "Çoklu SiPM Işık Paylaşımı &amp; Anger Haritası",
    opticsArrayHint: "Çoklu SiPM ısı haritası ve Anger konum kestirimi için 2×2, 4×4 veya 8×8 seçin.",
    opticsKpiAnger: "Anger (x, y) / DOI σ_xy",
    opticsLblGrease: "Yağ",
    opticsLblDetector: "Dedektör",
    opticsLblPhotons: "Foton",
    opticsLblPde: "PDE",
    btnRunOptics: "▶ Optik Çalıştır",
    btnCompareOptics: "Yüzeyleri Karşılaştır",
    opticsArrivalTitle: "İlk Foton Varış Histogramı",
    opticsTracksTitle: "Işın izi önizlemesi · motorun ilk 200 foton yolu",
    opticsTracksHint: "sürükleyerek döndürün · yeşil yüz: +Z dedektör",
    opticsLblSpin: "Döndür",
    opticsDetFace: "+Z dedektör yüzü",
    opticsPaths: "yol",
    opticsTrkDetected: "algılandı",
    opticsTrkAbsorbed: "soğruldu",
    opticsTrkEscaped: "kaçtı",
    opticsTrkLost: "kayıp",
    opticsCompareTitle: "Sargı Yüzeyi Karşılaştırması",
    opticsAxisCounts: "sayım",
    opticsThFinish: "Yüzey",
    opticsThLce: "LCE",
    opticsThEmitted: "Yayılan",
    opticsThDetected: "Tetiklenen",
    opticsThAbsorbed: "Soğurulan",
    opticsThEscaped: "Kaçan",
    opticsThLost: "Kayıp",
    opticsThMeanNs: "Ort. varış [ns]",
    opticsCompareNote: "Her yüzey için {n} foton. ground: UNIFIED mikrofaset Fresnel; analytic_lut: analitik Fresnel/PTFE tablosu (gerçek DAVIS değildir); gerçek Geant4 RealSurface 2.2 DAVIS LUT için realsurface_davis seçin (LSO/LYSO).",
    opticsKpiEmitted: "Yayılan foton",
    opticsKpiDetected: "Tetiklenen",
    opticsKpiLce: "Işık Toplama Verimi (LCE)",
    opticsKpiMeanArrival: "Ortalama Varış",
    opticsMsgRunning: "Hesaplanıyor…",
    opticsMsgDone: "Optik çalışma tamam",
    opticsEmpty: "Bir optik çalışma için ▶ Optik Çalıştır'a basın.",
    lblOptics: "Optik",
    tabOptuq: "Optimizasyon & UQ",
    ttlTabOptuq: "Tasarım optimizasyonu (Bayes, Pareto) ve belirsizlik nicemlemesi (Sobol, MC-UQ)",
    ttlOptuqRho: "UQ modu girdi korelasyonu rho ∈ [0, 1) (0 = bağımsız; > 0 Gauss kopula)",
    optuqLblMode: "Mod",
    optuqModeBayes: "Bayesian Optimizasyon",
    optuqModeUq: "MC UQ (Sobol · Saltelli/Jansen)",
    optuqModePareto: "Pareto Frontu",
    optuqLblBench: "Benchmark",
    optuqLblSeed: "Seed",
    optuqLblNInit: "n_init",
    optuqLblNIter: "n_iter",
    optuqLblNSamples: "n_samples",
    optuqLblSampling: "Örnekleme",
    optuqLblAcq: "Kazanım Fonksiyonu",
    optuqLblRho: "rho",
    btnRunOptuq: "▶ Çalıştır",
    optuqConvTitle: "İyileşme Eğrisi / f Dağılımı",
    optuqDistTitle: "Adaylar / Girdi–Çıktı",
    optuqMsgRunning: "Hesaplanıyor…",
    optuqMsgDone: "Optimizasyon / UQ çalışması tamam",
    optuqEmpty: "Bir çalışma için ▶ Çalıştır'a basın (Bayes / MC UQ / Pareto).",
    lblOptuq: "Optimizasyon & UQ",
    optuqKpiBest: "En iyi f",
    optuqKpiEvals: "Değerlendirme",
    optuqKpiLml: "GP LML",
    optuqKpiMean: "Ortalama μ",
    optuqKpiStd: "Std σ",
    optuqKpiSobol: "Sobol S₁ / S_T (Saltelli/Jansen)",
    optuqKpiCi95: "%95 CI",
    optuqKpiFront: "Pareto noktası",
    optuqKpiDom: "Baskın edilen",
    optuqKpiCands: "Aday",
    optuqAxisEval: "değerlendirme #",
    optuqAxisValue: "f(x)",
    optuqAxisX1: "x₁",
    optuqAxisX2: "x₂",
    optuqAxisCount: "sayım",
    optuqLgBest: "En iyi'ye kadar",
    optuqLgFront: "Pareto frontu",
    optuqLgAll: "Tüm noktalar",
    tabAnalysis: "Analiz",
    btnCancel: "■ İptal",
    btnCancelling: "⏳ İptal ediliyor...",
    jobCancelled: "Çalışma iptal edildi",
    shapeHex: "Altıgen prizma (karşılıklı yüzler, uzunluk)",
    lblCalibMode: "Model",
    btnCalibPreset: "EC Gerçek Veri Yükle",
    btnCalibUpload: "CSV / NPESv2 Yükle",
    btnRunCalibFit: "▶ Kalibre Et (Fit)",
    btnRunHoldout: "Holdout Doğrula",
    calibFitTitle: "Ölçüm vs Kalibre Model (Heckbert Eksen)",
    calibResidTitle: "Artıklar (y_ölçüm − y_model)",
    calibDataInputTitle: "Ölçüm Noktaları (x, y — CSV veya NPESv2)",
    calibCatalogTitle: "Açık Kaynak Veri Seti Kataloğu (DATASETS.md)",
    btnApplyCalib: "✓ Projeye Uygula & Önce/Sonra",
    evBenchTitle: "Harici MC Çapraz Kontrolü (EV — 13 Geant4 TOF-PET Çalışması)",
    evPolicyBadge: "EV · Kalibrasyona Dahil Değil",
    btnSweep1d: "1B Tarama",
    btnSweep2d: "2B Isı Haritası & Pareto",
    lblFastLod0: "Hızlı LOD-0",
    btnRunSweep2d: "▶ 2B Tarama & Pareto",
    sweepHeatmapTitle: "2B Parametre Isı Haritası (★ = Pareto Optimum)",
    sweepParetoTitle: "Pareto Trade-Off Cephesi (FWHM ↓ vs Verim/SNR ↑)",
    lgLow: "Düşük",
    lgHigh: "Yüksek",
    lgParetoFront: "Pareto Cephesi",
    lgOtherGrid: "Diğer Izgara",
    lblThick: "Kalınlık (mm)",
    lblPlanes: "Katman",
    optPlanes2: "2-Fold Çift",
    optPlanes3: "3-Fold Teleskop",
    lblActivityKbq: "Aktivite (kBq)",
    coincGeoTitle: "Çoklu Dedektör Geometrisi · Katı Açı Ω & Çakışma Hızları (R_true vs R_acc = 2τR₁R₂)",
    lgDetectors: "Dedektörler",
    lgSolidAngle: "Katı Açı Ω / LOR",
    lgSourceRays: "Kaynak / Müon İzleri",
    lgMeas: "Ölçüm",
    lgModelFit: "Model Fit",
    lgResid: "Artık",
    lblHwSource: "Kaynak",
    optHwAuto: "Oto (Osiloskop / PMT1-PMT2 / STM32)",
    optHwPmtPair: "PMT1-PMT2 Osiloskop CSV",
    optHwScope: "Tek Kanal Osiloskop CSV",
    optHwStm32: "STM32 Zaman Damgalı Olay CSV",
    lblPolarity: "Polarite",
    optPolPos: "Pozitif (+)",
    optPolNeg: "Negatif (−)",
    lblCompareAgainst: "Karşılaştır",
    optCmpMca: "Aktif MCA Spektrumu",
    optCmpTof: "Aktif TOF Δt Histogramı",
    btnUploadHwCsv: "+ Donanım CSV Yükle",
    btnRunHwBridge: "▶ Eşik-Çakışma & χ²/dof",
    hwCompareTitle: "Donanım Sayımı vs Simülasyon (Canlı Ölçekli Overlay)",
    lgHwCsv: "Donanım CSV",
    lgSim: "Simülasyon",
    hwResidTitle: "Canlı Pull Artıkları (O − E) / √σ² & χ²/dof",
    lgPullResid: "Pull Artık (σ)",
    hwWaveTitle: "Osiloskop / PMT1-PMT2 Dalga Formu Önizleme (V_th eşik çizgisi)",
    hwLiveTitle: "📡 Canlı STM32 / Seri Port DAQ Akışı (Web Serial + Simülatör)",
    btnLiveSerial: "🔌 Seri Port Bağla",
    btnLiveSim: "▶ Canlı STM32 Simülatörü",
    btnLiveClear: "Temizle",
    btnLiveToHv: "→ EC HV Platoya Aktar",
    hwLivePlotTitle: "Canlı Sayım Hızı & Çakışma Akışı (Ch1 / Ch2 / Coinc [Hz])",
    hwRawCsvTitle: "Ham Donanım CSV (Osiloskop `t_ns, V1, V2` veya STM32 `event_id, t1_ns, v1_mv, t2_ns, v2_mv`)",
    btnAbout: "Hakkında",
    btnPanels: "◀ Paneller",
    btnEnginesMenu: "⚙ Motorlar ▾",
    btnFileMenu: "📁 Dosya ▾",
    popEnginesTitle: "Çözücüler & Motor Durumu",
    popFileTitle: "İçe & Dışa Aktarma",
    lblVersion: "Sürüm:",
    lblBuild: "Yapı:",
    lblWhatsNew: "Yenilikler:",
    lblLoading: "yükleniyor…",
    lblAuthor: "Geliştirici:",
    lblLicense: "Lisans:",
    lblCitation: "Atıf (CITATION.cff):",
    aboutSubtitle: "Çok-Fizikli Radyasyon & Parçacık Dedektörü Çalışma Ortamı",
    lblRepo: "Kaynak Kod",
    btnCopyCitation: "Kopyala",
    lblShowWatermark: "Ekrandaki grafiklerde filigran göster (PNG/LaTeX çıktılarında kapalıdır)",
    btnShutdown: "⏻ Kapat",
    semiMcaBadge: "COMSOL 3B + Hecht MCA:",
    btnRunSemiMca: "▶ 3B Yarı İletken MCA",
    semiCceTitle: "Derinlik z (µm) → CCE(z) [%]: Analitik Hecht vs Sayısal Ramo",
    semiMcaTitle: "Yarı İletken MCA Spektrumu (Fano + ENC + Boşluk Kuyruklanması)",
    rootPanelTitle: "CERN ROOT 6.36 Yerel Analiz (TTree + TH1D::Fit)",
    btnRunRoot: "▶ ROOT Analiz Et",
    comsolBatchTitle: "COMSOL Multiphysics 6.1 Canlı Batch Çözücü (.mph)",
    btnRunComsol: "▶ .mph Çöz",
    lblSensorStage: "Sensör",
    btnSyncG4: "G4 → Zincir",
    btnRunChain: "▶ Zincir Çalıştır",
    chainWaveTitle: "Analog TIA (V_amp1/2) → TLV3601 (V_comp1/2) → SN74LVC1G08 (V_coinc)",
    chainWalkTitle: "Gerçek Donanım Time-Walk (ps) & Elektronik Jitter σ_t (ps)",
    sumChainDeck: "Üretilen Çok-Katlı Üretici SPICE Netlist (.cir)",
    hint3d: "Döndürmek için sürükleyin · Yakınlaştırmak için tekerlek (Kutu / Silindir / Özel .stl CAD)",
    lgOther: "diğer",
    btnResetView: "Görünümü Sıfırla",
    sumSpiceDeck: "Üretilen SPICE Netlist (.cir)",
    mcaSubtitle: "Darbe yüksekliği MCA histogramı & Gauss fotopik uyumu",
    lgMca: "MCA Sayım",
    lgGauss: "Gauss Uyum",
    lblComsolField: "COMSOL Alanı",
    lblMaterial: "Malzeme",
    lblDepth: "Derinlik z (µm)",
    optFieldSpiceAuto: "Oto (LTspice/ngspice)",
    optRamoOnly: "Sadece Ramo",
    btnRunField: "▶ Alan + Ramo Çalıştır",
    btnSolving: "⏳ Çözülüyor...",
    btnUploadComsol: "COMSOL .txt Yükle",
    ramoCurrentTitle: "Shockley–Ramo İndüklenen Akım i(t) [µA]",
    sumFieldDeck: "Shockley–Ramo → SPICE PWL Netlist (.cir)",
    lblParam: "Parametre",
    lblValues: "Değerler (virgülle)",
    btnRunSweep: "▶ Parametrik Tarama",
    btnSweeping: "⏳ Taranıyor...",
    sweepMetaHint: "Üst aşama SHA-256 önbelleğini otomatik yeniden kullanır",
    thValue: "Değer",
    thEff: "Verim (%)",
    thPeak: "Fotopik (mV)",
    thClip: "Kesim",
    thCache: "Önbellek",
    thTime: "Süre (ms)",
    lblSetup: "Düzenek",
    optMuon: "Kozmik Müon Hodoskopu (EJ-200 + PMT)",
    optPet: "511 keV Sırt-Sırta PET (LYSO + SiPM)",
    optTomo: "Kozmik Müon Saçılma Tomografisi (4-Katman + PoCA)",
    lblTomoMat: "Hedef",
    lblTomoThick: "Hedef X (mm)",
    lblTomoMom: "p_μ (MeV/c)",
    lblTomoTrkSep: "İzleyici Δz (mm)",
    lblStretchNs: "Stretcher τ (ns)",
    lblMcuUs: "STM32 τ_MCU (µs)",
    tomo2dTitle: "2B Saçılma Açısı Histogramı (Δθ_x, Δθ_y) [mrad]",
    tomoRmsZTitle: "PDG Highland θ_RMS vs Atom Numarası Z",
    tomoPocaTitle: "3B PoCA Z-Profili (Saçılma Gücü Σθ² vs Z [mm])", 
    lblTomoObjMat: "Gömülü Nesne",
    optTomoObjNone: "Yok (Tekdüze Plaka)",
    lblTomoObjSize: "Boyut (mm)",
    btnTomoDemoEmbed: "Demo Pb@Beton",
    voxelPocaTitle: "🧊 3B Voksel PoCA Saçılma Yoğunluğu Kesitleri — λ(x,y,z) [mrad²/cm]",
    sliceXyTitle: "XY Yatay Kesit (Z sabit)",
    sliceXzTitle: "XZ Düşey Kesit (Y sabit)",
    sliceYzTitle: "YZ Düşey Kesit (X sabit)", 
    lblSep: "Mesafe (mm)",
    lblOffset: "Kayma z (mm)",
    lblGate: "Kapı ±(ns)",
    lblDisc: "Ayrıştırıcı",
    optCfd: "CFD (Time-Walk Yok)",
    optLe: "Leading-Edge",
    lblEvents: "Olay",
    btnRunCoinc: "▶ Çakışma Çalıştır",
    tofTitle: "Uçuş Zamanı (TOF) Δt = t₂ − t₁ Histogramı & Gauss CTR Uyumu",
    lgCoinc: "Çakışma Sayımı",
    scatterTitle: "Ch1 – Ch2 Darbe Genliği Korelasyonu (Gerçek vs Rastgele)",
    lgTrueCoinc: "Gerçek Çakışma",
    lgAccCoinc: "Rastgele",
    grpGlobal: "Genel Tanımlar",
    grpComp: "Bileşen 1 (Dedektör)",
    grpSemi: "Yarı İletken & Alanlar",
    grpStudy: "Çalışma, Katalog & Dosyalar",
    nodeParams: "Parametreler",
    nodeGeo: "Geometri (CAD/İlkel)",
    nodeScint: "Sintilatör & Malzeme",
    nodeSource: "Radyasyon Kaynağı",
    nodeSensor: "Fotodedektör (SiPM/PMT)",
    nodeElec: "Elektronik (SPICE)",
    nodeField: "COMSOL Alan & Ramo",
    nodeStudy: "Çalışma & MCA Ayarları",
    nodeCatalog: "Üretici Kütüphanesi (.dfcomp)",
    nodeFiles: "Harici Dosyalar (Tümü)",
    paneFeatureTree: "Özellik Ağacı",
    btnFeatureTree: "🌳 Özellik Ağacı",
    ftPrimitive: "İlkel",
    ftExtrude: "Extrude",
    ftRevolve: "Revolve",
    ftChamfer: "Pah (Chamfer)",
    ftBoolean: "Boolean",
    ftPattern: "Desen",
    ftTransform: "Dönüşüm",
    ftNoData: "Parametrik CAD özellik ağacı yüklü değil.",
    ftSourceLabel: "CAD Ağacı",
    ftProjectOnly: "— Aktif Proje Geometrisi (.dfproj) —",
    ftRebuild: "▶ Yeniden Üret",
    ftRebuilding: "⏳ Üretiliyor…",
    ftLoadExample: "Örnek CAD Ağacı Yükle",
    ftBackProject: "Proje Görünümü",
    ftStepsTitle: "Özellik Adımları",
    ftParamsTitle: "Parametreler",
    ftProjectNodesTitle: "Proje Geometri Düğümleri",
    ftShieldNodesTitle: "Zırhlama Katmanları",
    ftSuppress: "Bastır",
    ftUnsuppress: "Etkinleştir",
    ftSuppressedTag: "BASTIRILDI",
    ftOutputTag: "ÇIKTI",
    ftWatertightOk: "Su geçirmez ✓",
    ftWatertightBad: "Açık / Hatalı ⚠",
    ftEmptyStep: "Boş katı",
    ftTris: "Üçgen",
    ftVerts: "Köşe",
    ftVol: "Hacim",
    ftArea: "Alan",
    ftLoadErr: "Özellik ağacı hatası",
    ftStepHint: "Adıma tıklayın: ara geometriyi 3B'de önizler; kutu: adımı bastırır.",
    ttlRendererBadge: "Etkin 3B çizim motoru (WebGL1 veya 2B yedek)",
    ttlFeatureTreeToggle: "Parametrik özellik ağacı panelini aç / kapat",
    titleParams: "Ayarlar — Genel Parametreler",
    cardParams: "Parametrik İfadeler (COMSOL Tarzı)",
    tipParams: "İpucu: Üstteki <b>Proje</b> menüsünden <code>hex_stl_lyso_sipm.dfproj.json</code> seçebilir veya pencereye <b>herhangi bir dosya</b> (.stl, .lib, .cir, COMSOL .txt, .dfproj.json) sürükleyip bırakabilirsiniz.",
    titleGeo: "Ayarlar — 3B Geometri (İlkel & CAD .stl)",
    titleField: "Ayarlar — COMSOL 6.x Alan & Shockley–Ramo",
    titleScint: "Ayarlar — Sintilatör Malzemesi",
    titleSource: "Ayarlar — Birincil Radyasyon Kaynağı",
    titleSensor: "Ayarlar — Fotodedektör (Üretici Kütüphanesi)",
    titleElec: "Ayarlar — SPICE Okuma Elektroniği",
    titleStudy: "Ayarlar — Çalışma & MCA",
    titleCatalog: "Üretici Bileşen Kataloğu (.dfcomp)",
    titleFiles: "Çalışma Alanı Harici Dosyaları",
    filesDesc: "Üstteki <b>📁 Dosya ▾ → + Dosya Ekle</b> menüsünden veya sürükle-bırak ile herhangi bir dosya yükleyin. Desteklenen türler (.dfproj.json, .stl, .lib/.cir, COMSOL .txt) ilgili fizik motoruna otomatik bağlanır; diğer tüm dosyalar çalışma alanında saklanır ve önizlenir.",
    btnPickAny: "Bilgisayardan Dosya Seç...",
    btnPreview: "Önizle",
    btnLoad: "Yükle",
    noFiles: "Henüz dışarıdan dosya eklenmedi.",
    g4Lod0Bar: "LOD-0 analitik MC aktif (gerçek Geant4 3B izleri ve CERN .root için Doğruluk → Oto / LOD-1 / LOD-2 seçin).",
    spiceLod0Deck: "Gerçek LTspice veya ngspice çalıştırıp otomatik .cir netlistini görmek için Doğruluk → LOD-1 / LOD-2 seçin.",
    fieldDeckHint: "Üretilen PWL netlistini görmek için SPICE açıkken Alan + Ramo Çalıştır'a basın.",
    readyMsg: "Hazır · DetForge Studio Yerel Çoklu-Fizik Orkestratörü",
    runningMsg: "Çoklu-fizik boru hattı çalıştırılıyor (Geant4 + SPICE)...",
    metricPeak: "Fotopik Merkezi",
    metricRes: "Enerji Çözünürlüğü (R)",
    metricEff: "Etkileşim & PDE/QE",
    metricCharge: "Ortalama Yük & Gürültü",
    metricDrift: "Taşıyıcı Sürüklenme Süresi",
    metricRamo: "Shockley–Ramo İntegrali",
    metricGrid: "COMSOL Izgarası & Çiftler",
    metricSpicePeak: "SPICE TIA Tepe Gerilimi",
    metricTofMean: "TOF Merkezi Δt",
    metricCtr: "Zamanlama FWHM (CTR)",
    metricTrueAcc: "Gerçek / Rastgele",
    metricRandRate: "Rastgele Oran (2τR₁R₂)",
    // FEM / Analysis tabs and untranslated labels (i18n sweep)
    ttlPanels: "Yan panelleri gizle / göster",
    hwProbing: "Motorlar yoklanıyor...",
    ttlAnyFile: "Her dosya (.dfproj.json, .stl, .lib, .cir, COMSOL .txt, .csv, .asc, ...)",
    ttlShutdown: "Sunucuyu temizce durdur",
    inspectorDefault: "Ayarlar — Parametreler",
    ttlTabFem: "FEM ısı / yapısal / elektrostatik (projenin physics bloğu)",
    ttlTabAnalysis: "Arşivlenmiş koşuların Python / ROOT analizi",
    runMetaReady: "Hazır",
    lgElectron: "e⁻ (elektron)",
    phCalibPeaks: "mV:keV, mV:keV (ör. 310:661.7, 620:1332.5)",
    phAuto: "oto",
    ttlFastLod0: "Hızlı LOD-0 analitik MC + davranışsal TIA",
    optConcrete: "Beton (Z=11.1)",
    optAirEmpty: "Hava (boş)",
    ttlCenterX: "Merkez X (mm)",
    ttlCenterY: "Merkez Y (mm)",
    ttlCenterZ: "Merkez Z (mm)",
    optDirectPwl: "Doğrudan PWL (15 pF)",
    lblEngine: "Motor",
    optAutoLtspice: "Oto (LTspice)",
    optBehavioralShort: "Davranışsal",
    ttlSyncG4: "Aktif Geant4/MCA ortalama yükünü Q1/Q2 olarak aktar",
    optCztLow: "CZT (300 K · düşük μτ_h)",
    optCdteLow: "CdTe (300 K · düşük μτ_h)",
    ttlOverride: "Alan-malzeme uyuşmazlığında yine de çalıştır",
    lblOverride: "Yine de çalıştır",
    lgCceNum: "Sayısal CCE(z)",
    lgHecht: "Analitik Hecht",
    lgEShare: "e⁻ Payı",
    lgHShare: "h⁺ Payı",
    phRootPath: "Boş bırak = En son Geant4 step2_hits.root",
    rootSummaryInit: "Geant4 step2_hits.root dosyasını yerel WSL2 CERN ROOT ile inceleyin.",
    phComsolStudy: "std1 (ops.)",
    comsolLogInit: "COMSOL 6.1 comsolbatch.exe hazır. Bir .mph dosya yolu girip çalıştırın.",
    optCalSat: "SiPM Doyumu (#1 Hamburg)",
    optCalWalk: "Ön kenar kayması (#4 LYSO CTR)",
    optCalHv: "PMT YG Kazancı (#5 NNVT N2014)",
    optCalDcrThr: "PMT DCR Eşiği (#5 NNVT N2014 · 800 V)",
    optCalPeak: "Gama Fotopiki (#6/#7/#8)",
    loadingDots: "Yükleniyor...",
    thStudyG4: "Çalışma (Geant4 v2_Detailed)",
    thReadoutSurface: "Okuma / Yüzey",
    anLblRun: "Koşu",
    ttlReloadRuns: "Koşu arşivini yeniden yükle",
    anLblTemplate: "Şablon",
    ttlWallClock: "Gerçek zaman sınırı",
    anLblTimeout: "Zaman aşımı (s)",
    ttlMemLimit: "Betik sürecinin bellek sınırı (RLIMIT_DATA)",
    anLblMem: "Bellek (MB)",
    anRunBtn: "▶ Analizi çalıştır",
    ttlSaveCopy: "Düzenleyicideki betiği kendi kopyanız olarak kaydet (analysis/user/)",
    anSaveCopy: "Kopya kaydet…",
    ttlDeleteCopy: "Bu kullanıcı kopyasını sil",
    anDeleteCopy: "Kopyayı sil",
    ttlRunZip: "Seçili koşunun tüm verisi (zip)",
    anRunData: "⬇ Koşu verisi",
    ttlRunReport: "Seçili koşunun raporu (Markdown): seed, sürüm, proje SHA-256, özet",
    anRunReport: "⬇ Rapor",
    ttlRunPlot: "Seçili koşunun grafiği (PNG)",
    anRunPlot: "⬇ Grafik",
    ttlResultZip: "Gösterilen analizin betiği, çıktıları, grafikleri ve raporu",
    anResultData: "⬇ Analiz sonucu",
    anLoadingTemplates: "Şablonlar yükleniyor…",
    anModified: "● değişti",
    anNoAnalysis: "Henüz analiz yok.",
    anSubPlots: "Grafikler",
    anSubTables: "Tablolar",
    anSubConsole: "Konsol",
    anSubReport: "Rapor",
    anSubHistory: "Geçmiş",
    anPlotsHint: "<code>detforge.save_figure</code> / <code>detforge::save_canvas</code> ile kaydedilen grafikler burada görünür.",
    anTablesHint: "<code>save_table</code> ile kaydedilen tablolar burada görünür.",
    thMeanPe: "Ort. PE",
    errProjectLoad: "Proje yükleme hatası",
    btnRunFem: "▶ Yalnız FEM Çalıştır",
    btnFemToField: "→ Alanı Ramo / 3B MCA'ya Gönder",
    btnFemCompareCzt: "⚖ Düzlemsel vs Pikselli CZT (Küçük Piksel MCA)",
    lblFemCztIrrad: "Işınlama:",
    optFemCztCathode: "Katot (varsayılan)",
    optFemCztAnode: "Anot",
    optFemCztSide: "Yan",
    femCztTitle: "Küçük Piksel Etkisi: Düzlemsel vs 2×2 mm Pikselli CZT (662 keV, 3B FEM + XCOM/Compton/Ramo MCA)",
    femCztLgPlanar: "Düzlemsel CZT (delik kuyruklanması)",
    femCztLgPixel: "Pikselli CZT (2×2 mm)",
    femCztMcaTitle: "662 keV Fotopik Spektrum Karşılaştırması (3B MCA)",
    femCztCceTitle: "Derinliğe Bağlı CCE(z) & Ağırlık Potansiyeli Φw(z)",
    femCztMPhiw: "Φw(L/2) Piksel vs Düzlemsel",
    femCztMCce: "Ortalama CCE (%)",
    femCztMTail: "Delik Kuyruk Oranı (%)",
    femCztMFwhm: "Fotopik FWHM (keV)",
    femCztPixelGain: "pikselli kazanç",
    femCztHoleTail: "kuyruk değişimi",
    femCztRunning: "3B FEM (Düzlemsel + Pikselli CZT) ve 662 keV Hecht/Ramo MCA çözülüyor…",
    femCztDone: "Küçük Piksel karşılaştırması hazır: CCE {ccePx}% vs {ccePl}% (Φw={phiPx})",
    femNoElectrostatics: "Bu projede elektrostatik FEM bloğu yok (ör. fem_czt_pixelated veya fem_cdte_detector açın).",
    femExportingField: "3B FEM elektrostatik ve ağırlık potansiyeli aktarılıyor…",
    femExportedField: "3B FEM alanı aktarıldı: {path} (Φw(orta) = {phiw})",
    femHeat: "Isı",
    femStructural: "Yapısal",
    femElectrostatics: "Elektrostatik",
    femAlong: "{axis} ekseni boyunca",
    femSensor: "sensör",
    femTransient: "geçici",
    femSteady: "kararlı",
    femTets: "dörtyüzlü",
    femThermalStrain: "ısıl gerinim",
    femPcgIt: "PCG adımı",
    femEmptyNoProject: "Açık proje yok.",
    femEmptyNotRun: "Projede FEM (<code>physics</code>) bloğu var ama henüz çözülmedi: çalışmayı hesaplayın ya da \"Yalnız FEM Çalıştır\"a basın.",
    femEmptyNoBlock: "Bu sekme boş, çünkü seçili proje (<b>{name}</b>) bir FEM <code>physics</code> bloğu içermiyor. Isı, yapısal ve elektrostatik çözümler yalnız bu blok tanımlıysa üretilir.",
    femEmptyHelp: "Hazır bir FEM örneği açın ya da bu projeye başlangıç bloğu ekleyin (FR4 kart + SiPM kalıbı + ASIC ısı kaynağı; ağ, malzeme ve sınır koşulları sonra Ayarlar panelinden düzenlenebilir).",
    femOpenExample: "Örneği aç: {name}",
    femAddBlock: "+ Projeye FEM bloğu ekle",
    femExampleMissing: "Örnek listede yok: {path}",
    femBlockAdded: "FEM bloğu eklendi (fem_sipm_heating şablonu). \"Yalnız FEM Çalıştır\" ile çözün; kalıcı olması için projeyi kaydedin.",
    femNoBlock: "Projede physics bloğu yok (bkz. examples/fem_*.dfproj.json).",
    femSubmitting: "FEM işi gönderiliyor…",
    femSubmitFailed: "FEM işi gönderilemedi (HTTP {status})",
    femPollFailed: "İş durumu alınamadı (HTTP {status})",
    femJobDone: "FEM işi {id} tamamlandı.",
    femJobFailed: "FEM işi başarısız",
    femJobCancelled: "FEM işi iptal edildi.",
    femJob: "FEM işi",
    femError: "FEM hatası",
    anConfirmDiscard: "Düzenleyicideki kaydedilmemiş değişiklikler atılsın mı?",
    anRunsUnavailable: "Koşu arşivine ulaşılamıyor",
    anNoRuns: "— arşivde koşu yok: önce bir çalışma ya da tarama hesaplayın —",
    anTemplatesUnavailable: "Şablonlar alınamadı",
    anGroupBuiltin: "Yerleşik şablonlar (salt okunur)",
    anGroupUser: "Kopyalarım (analysis/user)",
    anEmptyScriptOpt: "— boş betik —",
    anTemplateLoadFailed: "Şablon yüklenemedi",
    anDefinesVoid: "void analysis() tanımlar",
    anYourCopy: "kopyanız",
    anYourCopyOf: "{src} şablonunun kopyanız",
    anKindMismatch: "Bu şablon {want} koşusu bekliyor; seçili koşu {got} türünde.",
    anSettings: "Ayarlar (betiğin başındaki değişkenler)",
    anEmptyScriptInfo: "Boş betik: kendi analizinizi yazın. <code>detforge</code> (Python) ve <code>detforge.h</code> (ROOT) seçili koşuyu yükler.",
    anEnvReady: "Analiz ortamı hazır: Python {py} · ROOT: {root}",
    anRootMissing: "bulunamadı (yalnız C++ şablonları etkilenir)",
    anEnvChecking: "Analiz ortamı kontrol ediliyor (WSL)…",
    anEnvNotConfigured: "Analiz ortamı yapılandırılmamış: env_profile.json özel bir Python yorumlayıcısı göstermiyor.",
    anEnvNoPython: "WSL Python yorumlayıcısı çalışmadı (<code>{py}</code>). {detail}",
    anEnvMissingModules: "WSL Python çalışıyor ama şu modüller eksik: <b>{mods}</b>. Python şablonları bu yüzden hata verir.",
    anEnvSetupHelp: "Kurulum (bir kez, depo kökünde PowerShell'de; Miniforge + conda ortamı <code>detforge</code> kurulur, internet gerekir):",
    anCopy: "Kopyala",
    anCopied: "✓ Kopyalandı",
    anEnvRecheck: "Yeniden kontrol et",
    anBuiltinPeak: "Yerleşik fotopik fiti (Rust)",
    anBuiltinHelp: "Ortam olmadan da çalışır: seçili koşunun olay başına darbe yüksekliklerine Gauss + doğrusal arka plan fiti (photopeak_fwhm şablonuyla aynı model).",
    anSelectRunFirst: "Önce arşivden bir koşu seçin.",
    anPkMean: "Ortalama",
    anPkResolution: "Çözünürlük (FWHM/ortalama)",
    anPkEngine: "Motorun kendi fiti",
    anPkWindow: "Fit penceresi",
    anPkEvents: "Penceredeki olay",
    anBuiltinModel: "Model: A·exp(−(x−μ)²/2σ²) + b₀ + b₁(x−μ), Poisson ağırlıklı, pencere μ ± 2.5σ, σ başına 4 kutu, 3 geçiş.",
    anBuiltinDone: "Yerleşik fotopik fiti tamamlandı ({run}).",
    anPromptCopyName: "Kopyanızın adı (küçük harf, rakam ve _; analysis/user/ içine kaydedilir):",
    anConfirmOverwrite: "'{name}' kopyanızın üzerine yazılsın mı?",
    anSavedAs: "Kaydedildi:",
    anSaveFailed: "Kaydetme başarısız",
    anConfirmDelete: "'{id}' kopyanız (analysis/user/{id}/) silinsin mi? Geri alınamaz.",
    anDeleted: "{id} silindi.",
    anDeleteFailed: "Silme başarısız",
    anCancelBtn: "■ İptal",
    anCancelling: "⏳ İptal ediliyor...",
    anCannotStart: "Başlatılamadı",
    anFailedToRun: "Analiz çalıştırılamadı",
    anCancelled: "Analiz {id} iptal edildi.",
    anQueued: "Sırada",
    anRunning: "Çalışıyor:",
    anLostTrack: "Analizin izi kaybedildi",
    anCancelFailed: "İptal başarısız",
    anEmpty: "boş",
    anFirstRows: "İlk {n} satır gösteriliyor — tamamı için CSV'yi indirin.",
    anCannotLoad: "Analiz {id} yüklenemedi",
    anOutputFiles: "{n} çıktı dosyası",
    anInputModified: "girdi koşusu betik sırasında değişti!",
    anNoPlots: "Grafik yok.",
    anNoTables: "Tablo yok.",
    anNoReport: "(betik report.md yazmadı — detforge.report(...) kullanın)",
    anNoHistory: "Bu koşuda henüz analiz yok.",
    anEditorFailed: "Kod düzenleyici yüklenemedi (ui/vendor/codemirror).",
    anNoApi: "Bu sunucuda analiz API'si yok — df-server'ı kullanın.",
    errOf: "{what} hatası",
    lblVCD: "VCD",
    lblSweep: "Tarama",
    lblSpectroscopy: "Spektroskopi",
    lblSave: "Kaydetme",
    lblValidation: "Doğrulama",
    tabHistory: "Geçmiş",
    tabBench: "Doğrulama",
    benchTitle: "Doğrulama panosu",
    benchNote: "Doğrulama çalışmaları sürmektedir; benchmark veri setleri bu açık kaynak sürümde yer almaz (bkz. scripts/fetch_and_calibrate.py).",
    benchStPass: "BAŞARILI",
    benchStFail: "BAŞARISIZ",
    benchStBlocked: "ENGELLİ",
    benchStNotEval: "ÖLÇÜLMEDİ",
    benchStUnknown: "?",
    benchColId: "ID",
    benchColBench: "Karşılaştırma",
    benchColResult: "Sonuç",
    benchColReason: "Neden / sayılar",
    benchColDate: "Tarih",
    benchColSource: "Kaynak",
    benchNoDoi: "DOI yok",
    benchNoDate: "belirtilmemiş",
    histTitle: "Son 20 çalıştırma",
    histRefresh: "Yenile",
    histCompare: "Karşılaştır",
    histHint: "İki çalıştırma seçip Karşılaştır'a bas.",
    histPick2: "Tam iki çalıştırma seçin.",
    histNone: "Arşivde çalıştırma yok.",
    histLoadFail: "Geçmiş yüklenemedi",
    histJobs: "Etkin işler",
    histColRun: "Çalıştırma",
    histColKind: "Tür",
    histColProject: "Proje",
    histColTime: "Zaman",
    histMetric: "Metrik",
    histDelta: "Fark",
    histOnlyDiff: "Yalnız farklılar",
    histNoMetrics: "Karşılaştırılacak sayısal alan yok.",
    lblSPICEChain: "SPICE zinciri",
    lblNPESImport: "NPES içe aktarma",
    lblLabScan: "Lab taraması",
    lblLaTeX: "LaTeX",
    lblHoldout: "Holdout",
    lblHardwareBridge: "Donanım köprüsü",
    lblFilePreview: "Dosya önizleme",
    lblField: "Alan",
    lblExpOverlay: "Deney karşılaştırma",
    lblDatasetCatalog: "Veri seti kataloğu",
    lblCoincidence: "Çakışma",
    lblCatalog: "Katalog",
    lblCancel: "İptal",
    lblCalibration: "Kalibrasyon",
    lblCOMSOLBatch: "COMSOL toplu çözüm",
    lblCERNROOT: "CERN ROOT",
    lblBundle: "Paket",
    lbl2DSweep: "2B tarama",
    lbl3DSemiMCA: "3B yarı iletken MCA",
    lblEVLoad: "EV yükleme",
    lblUpload: "Yükleme",
    msgSelectLib: "Bir .lib/.cir dosyası seçin ve kimlik girin.",
    msgServerStopped: "✓ DetForge Studio sunucusu temizce durduruldu. Bu sekmeyi kapatabilirsiniz.",
    msgRunG4First: "Yükü aktarmak için önce bir Geant4/MCA çalışması hesaplayın.",
    msgRunBeforeLatex: "LaTeX dışa aktarmadan önce bir çalışma hesaplayın.",
    msgRunCoincFirst: "Önce Çakışma & TOF çalıştırın.",
    msgEnterMph: "Önce bir COMSOL .mph dosya yolu girin.",
    msgBaseNotLoaded: "Temel proje yüklenmedi.",
    msgNoRunsExport: "Dışa aktarılacak koşu yok.",
    msgFileNameRequired: "Dosya adı gerekli.",
    errWord: "Hata",
    msgInvalidProject: "Geçersiz proje ({n})",
    msgInitFailed: "Başlatma başarısız",
    msgWizardSaveWarn: "Sihirbaz kaydetme uyarısı",
    msgComsolRunning: "COMSOL 6.1 comsolbatch.exe çalışıyor: {mph}...",
    msgComsolDone: "COMSOL 6.1 toplu çözüm {s} s'de tamamlandı.",
    msgLoaded: "Yüklendi: {name}",
    msgExportedCsv: "{n} koşu detforge_run_comparison.csv dosyasına aktarıldı",
    msgExportedTex: "LaTeX tablosu ({n} koşu) detforge_run_comparison.tex dosyasına aktarıldı ve kopyalandı",
    msgExportedLatex: "LaTeX raporu dışa aktarıldı ({file})",
    msgPlateauApplied: "EC plato V_op = {v} V etkin projeye uygulandı.",
    msgSyncedCharge: "Geant4/MCA ortalama yükü ({q} pC) çok katlı SPICE zincirine aktarıldı.",
    msgSweepDone: "Tarama {p} ({n} nokta) · {ms} ms.",
    msgSweep2dDone: "2B tarama {x} × {y}: {n} Pareto ({ms} ms).",
    msgEvents: "{n} olay.",
    msgImportedSpectrum: "{v} spektrumu içe aktarıldı ({n} kutu, {det})",
    msgExportedVcd: "IEEE 1364 VCD dışa aktarıldı ({file}, GTKWave/STM32 için {n} olay).",
    lblCurves: "Eğriler",
    lblKey: "anahtarı",
    holdoutNeedFit: "Önce kalibrasyon fitini çalıştırın.",
    holdoutStaleFit: "Mod değişti: holdout kontrolünden önce bu mod için fiti yeniden çalıştırın.",
    holdoutUsesSet: "Fit parametrelerini kütüphanedeki holdout seti '{set}' ile doğrular (fitte hiç kullanılmamış bağımsız noktalar girin).",
    holdoutNoSet: "'{mode}' modeli için kütüphanede holdout seti yok; holdout doğrulaması bu model için yapılamaz.",
    holdoutSamePoints: "Girilen noktalar fitte kullanılanlarla aynı: bu bir holdout doğrulaması olmaz. Fitte kullanılmamış bağımsız ölçüm noktaları girin.",
    phRoiAuto: "oto",
    ttlRoiAuto: "Boş = fotopik üzerinde otomatik ROI (merkez ± 1.25 FWHM)",
    roiAutoTag: "oto: fotopik",
    tabAssistant: "Asistan",
    ttlTabAssistant: "Yerel belge asistanı ve rehberli başlangıç (yalnız 127.0.0.1)",
    asstPrivacy: "🔒 Tamamen yerel (127.0.0.1): Bilgi tabanı (BM25) ve isteğe bağlı Ollama bu bilgisayarda çalışır; dış ağa hiçbir veri gönderilmez.",
    asstChatTitle: "Yerel Belge Asistanı (BM25 + Ollama)",
    asstReady: "Hazır (yerel arama + isteğe bağlı Ollama).",
    asstLblModel: "Model",
    asstLblUrl: "Yerel Sunucu",
    asstQueryPh: "Örn: SiPM satürasyonu veya bias_mismatch eşiği nedir?",
    btnAsstAsk: "💬 Sor & Kaynakları Göster",
    asstAnswerInit: "Belgeye dayalı yanıt burada görünür. Belgelerde yoksa \"Belgede yok\" döner.",
    asstSourcesTitle: "Kaynak Belgeler (BM25):",
    asstGuideTitle: "Rehberli Başlangıç Sihirbazı (Kural Tabanlı)",
    asstGuideDesc: "Ollama olmadan da çalışır; öneri yalnız \"Uygula\"ya bastığınızda etkinleşir.",
    asstLblMeas: "Ne Ölçülecek?",
    asstMeasGamma: "Gama Spektroskopisi (511 / 662 keV)",
    asstMeasPet: "TOF-PET Çift Foton",
    asstMeasMuon: "Kozmik Müon Çakışma",
    asstMeasOther: "Genel 3B / Tarama",
    asstLblCrystal: "Kristal / Sintilatör",
    asstLblSensor: "Sensör",
    asstLblElec: "Elektronik",
    asstAny: "Fark etmez",
    asstElecTia: "Hızlı TIA / SPICE",
    asstElecCoinc: "Çakışma & TOF",
    asstElecBehav: "Davranışsal (LOD-0)",
    btnAsstGuide: "🧭 Öneri Al",
    btnAsstApply: "▶ Uygula",
    asstGuideInit: "Ölçüm, kristal, sensör ve elektronik seçip \"Öneri Al\"a tıklayın.",
    asstAsking: "Belgeler aranıyor...",
    asstGuiding: "Öneri hesaplanıyor...",
    asstStatusLlm: "Ollama yanıtladı (BM25 kaynaklı).",
    asstStatusFallback: "Kural tabanlı özet (Ollama kapalı/erişilemedi).",
    asstStatusNotInDocs: "Belgede yok (uydurma engellendi).",
    asstNoSources: "Eşleşen belge kaynağı yok.",
    asstApplied: "Asistan önerisi uygulandı: {id} ({tab})",
    tabDaq: "DAQ / DSP",
    ttlTabDaq: "DAQ / DSP: analog TIA/SPICE → ADC → FPGA filtre → TDC + M-of-N",
    daqLblSource: "Kaynak",
    daqSrcSynthetic: "TIA/Müon Darbe Dizisi",
    daqSrcStudy: "Aktif Çalışma TIA/SPICE",
    daqLblFs: "ADC f_s (MSPS)",
    daqLblBits: "Bit (N)",
    daqLblFsr: "FSR (V)",
    daqLblNoise: "Gürültü (mV)",
    daqLblJitter: "Jitter (ps)",
    daqLblFilter: "FPGA Filtre",
    daqFiltTrap: "Trapezoid (f64)",
    daqFiltTrapFixed: "Trapezoid (Q24 Sabit)",
    daqFiltCrRc: "CR-RC^n Şekillendirici",
    daqFiltMa: "Hareketli Ortalama",
    daqLblRise: "Yükseliş",
    daqLblFlat: "Düz Tepe",
    daqLblTrig: "Tetikleme",
    daqTrigDcfd: "dCFD (Sabit Oran)",
    daqTrigLed: "Yükselen Kenar",
    daqLblThresh: "Eşik (mV)",
    daqLblBlr: "BLR",
    ttlDaqBlr: "Üstel taban hattı düzeltici (BLR)",
    daqLblTdcPs: "TDC LSB (ps)",
    daqLblMofN: "M / 4",
    daqLblCoincWin: "Pencere (ns)",
    daqLblVeto: "Veto",
    ttlDaqVeto: "Karşıt-çakışma veto kanalı",
    btnRunDaq: "▶ DAQ / DSP Çalıştır",
    btnDaqUseSpice: "SPICE Dalga Formunu Aktar",
    ttlDaqUseSpice: "Aktif çalışmanın TIA/SPICE dalga formunu ADC→FPGA→TDC hattına aktar",
    daqWaveTitle: "Ham Analog vs ADC Sayısallaştırılmış vs FPGA Filtrelenmiş Dalga Formu",
    daqLgRaw: "Ham Analog (mV)",
    daqLgDigitized: "ADC Sayısallaştırılmış",
    daqLgFiltered: "FPGA Filtrelenmiş",
    daqLgTriggers: "Tetik (dCFD/LED)",
    daqEnergyTitle: "Enerji / Darbe Yüksekliği Histogramı",
    daqTimeTitle: "TDC Varış Zamanı Histogramı",
    daqMsgRunning: "DAQ / DSP zinciri çalıştırılıyor…",
    daqMsgDone: "Tamamlandı",
    daqMsgNoStudyWave: "Aktif çalışmada TIA/SPICE dalga formu yok; sentetik TIA dizisi kullanıldı.",
    lblDaq: "DAQ / DSP",
    daqMetricAdc: "ADC (ENOB & SINAD)",
    daqMetricDsp: "FPGA DSP & Tetik",
    daqMetricEnergy: "Enerji Histogramı",
    daqMetricTdc: "TDC Zamanlama",
    daqMetricCoinc: "M-of-N + Veto Tetik",
    daqAxisCounts: "Sayım",
    tabImaging: "Görüntüleme (Tomografi)",
    ttlTabImaging: "Tomografik yeniden yapılandırma: FBP / OSEM / müon saçılması (df-imaging)",
    imgLblMode: "Mod",
    imgLblN: "Boyut (px)",
    imgLblAngles: "Açı",
    imgLblFilter: "Filtre",
    imgLblMethod: "Yöntem",
    imgLblIter: "İterasyon",
    imgLblSubsets: "Alt küme",
    imgLblSeed: "Seed",
    imgLblVoxel: "Voxel (mm)",
    imgLblMomentum: "Muon p (MeV/c)",
    imgLblTracks: "İz sayısı",
    imgLblColormap: "Renk skalası",
    imgLblAxis: "Kesit ekseni",
    imgLblSlice: "Kesit",
    btnRunImaging: "▶ Görüntüleme Çalıştır",
    btnImgUploadCsv: "↑ Veri CSV",
    btnImgImportRoot: "↑ ROOT (.root)",
    imgRootNeedPath: "Önce çalışma alanı içi .root dosya yolunu girin (örn. runs/sim.root).",
    imgMsgRootDone: "ROOT verisi yeniden yapılandırıldı",
    imgUploadMuonUnsupported: "CSV yükleme FBP/OSEM sinogramı, Compton liste modu veya 12 sütunlu müon izi içindir.",
    imgMsgUploadedDone: "CSV verisi yeniden yapılandırıldı",
    imgViewTitle: "Yeniden Yapılandırılmış Görüntü (kesit)",
    imgProfilesTitle: "Satır / Sütun Profilleri",
    imgMsgRunning: "Yeniden yapılandırma çalıştırılıyor…",
    imgMsgDone: "Tamamlandı",
    imgEmpty: "Henüz görüntü yok — “Çalıştır”a tıklayın.",
    imgMetricDims: "Boyut",
    imgMetricPsnr: "PSNR (dB)",
    imgMetricSsim: "SSIM",
    imgMetricStats: "Min / Ort / Maks",
    imgMetricMuons: "Müon izleri / PoCA tepe",
    imgMetricIterations: "İterasyon",
    imgAxisRow: "Satır profili",
    imgAxisCol: "Sütun profili",
    tabRadiation: "Radyasyon & Yaşlanma",
    ttlTabRadiation: "Radyasyon hasarı & yaşlanma (df-radiation): akı/doz profili, DCR/LCE/çözünürlük/CTR, EOL eşiği",
    radLblScint: "Sintilatör",
    radLblParticle: "Parçacık",
    radPartNeutron: "1 MeV Nötron",
    radPartProton: "Proton",
    radPartGamma: "Gama",
    radPartElectron: "Elektron",
    radLblAlpha: "α_ref",
    radLblTauRef: "τ_ref (s)",
    radLblEa: "E_a (eV)",
    radLblSigma: "σ_peak (1/cm·Gy)",
    radLblKly: "k_LY (1/Gy)",
    radLblPathCm: "Yol (cm)",
    radLblLce0: "LCE₀",
    radLblRes0: "FWHM₀ (%)",
    radLblCtr0: "CTR₀ (ps)",
    radLblEolDcr: "EOL DCR (kHz)",
    radLblEolLce: "EOL LCE Oranı",
    radLblEolRes: "EOL FWHM (%)",
    radLblEolCtr: "EOL CTR (ps)",
    btnRunRadiation: "▶ Yaşlanma Hesapla",
    btnRadPreset5yr: "5 Yıl LYSO+SiPM",
    btnRadAddStep: "+ Adım Ekle",
    btnRadResetSteps: "Profili Sıfırla",
    radProfileTitle: "Akı / Doz Zaman Profili Editörü",
    radProfileHint: "Satır başına bir adım: süre_gün, akı_[1/cm²·s], doz_hızı_[Gy/s], sıcaklık_K",
    radProfilePh: "süre_gün, akı_cm2_s, doz_hızı_Gy_s, sıcaklık_K",
    radDcrTitle: "Zamanla SiPM DCR Bozunması (kHz)",
    radLceTitle: "Zamanla LCE / LY / PDE Bozunması",
    radResTitle: "Enerji Çözünürlüğü FWHM (%) Bozunması",
    radCtrTitle: "Zamanlama Çözünürlüğü CTR (ps) Bozunması",
    radMsgRunning: "Radyasyon yaşlanması hesaplanıyor…",
    radMsgDone: "Tamamlandı",
    radEmpty: "Henüz sonuç yok — “Yaşlanma Hesapla”ya tıklayın.",
    radEolOk: "✓ Ömür Sonu (EOL) Eşiği Aşılmadı — Tüm metrikler {years} yıl boyunca sınır içinde.",
    radEolBreach: "⚠ Ömür Sonu (EOL) Eşiği Aşıldı: ilk ihlal [{metric}] — {years} yıl ({days} gün).",
    radMetricDcr: "Son DCR (T_ref) & ΔV_bd",
    radMetricLce: "Son LCE & LY Oranı",
    radMetricRes: "Son Enerji Çözünürlüğü",
    radMetricCtr: "Son CTR (Zamanlama)",
    radMetricDose: "Etkin Doz & Akı (Φ_eff)",
    radMetricEol: "Ömür Sonu (EOL) Durumu",
    radAxisYears: "Yıl",
    radLgEol: "EOL Eşiği",
    radSyntheticNote: "Not: Varsayılan hasar katsayıları sentetik 5 yıllık senaryo parametreleridir; kütüphane ön ayarları kalibre edilmedikçe 0.0 (ÖLÇÜLMEDİ) değerindedir.",
    radErrEmptyProfile: "Profil editöründe en az bir geçerli adım satırı olmalı (süre_gün, akı, doz_hızı, sıcaklık_K).",
    tabNeutron: "Nötron & PSD",
    ttlTabNeutron: "Nötron & PSD (df-neutron): 2B PSD yoğunluk haritası, FoM hesaplayıcı ve moderatör kalınlık tarayıcı",
    neutLblMode: "Mod",
    neutModePsd: "2B PSD Yoğunluk Haritası",
    neutModeFom: "FoM Hesaplayıcı",
    neutModeMod: "Moderatör Kalınlık Tarayıcı",
    neutLblEvents: "Olay / Sınıf",
    neutLblNoise: "Gürültü σ",
    neutLblEBins: "E Bin",
    neutLblRBins: "Oran Bin",
    neutLblMat: "Moderatör",
    neutMatWater: "Su (H₂O)",
    neutMatGraphite: "Grafit",
    neutMatCustom: "Özel",
    neutLblPoints: "Nokta",
    neutLblSeed: "Seed",
    btnRunNeutron: "▶ Nötron / PSD Çalıştır",
    btnNeutUploadCsv: "↑ Dalga Formu CSV",
    neutLblBase: "Taban (N)",
    neutLblShortGate: "Kısa Kapı (N)",
    neutLblSplit: "PSD Kesim",
    neutMsgCsvDone: "Dalga formu CSV analiz edildi",
    imgLblEvents: "Olay",
    imgLblEres: "ΔE FWHM @662 keV (%)",
    imgViewTitleCompton: "LM-MLEM görüntüsü (kaynak düzlemi, + gerçek kaynaklar)",
    imgProfilesTitleCompton: "Tek geçişli koni geri izdüşümü + ARM dağılımı",
    imgArmTitle: "Açısal çözünürlük ölçüsü (ARM)",
    imgMetricCones: "Compton konisi",
    imgMetricGenerated: "üretilen foton",
    imgMetricArm: "ARM FWHM",
    imgMetricPeakErr: "Tepe → en yakın kaynak",
    tabPcb: "PCB Tasarımı",
    pcbLblBoard: "Kart",
    pcbAnHeading: "Analiz",
    pcbAnSub: "TIA taşıyıcı kartı: yerleşim, yönlendirme, parazitik çıkarımı, darbe etkisi ve Gerber çıktısı.",
    pcbBoardCarrier: "LYSO SiPM + Hızlı TIA taşıyıcı",
    pcbBoardFaulty: "Kasıtlı hatalı kart (DRC gösterimi)",
    pcbLblStackup: "Katman",
    pcbStack2: "2 katman FR-4",
    pcbStack4: "4 katman FR-4 (GND düzlemi)",
    pcbLblRouter: "Yönlendirici",
    pcbLblSilk: "Serigrafi",
    btnPcbSyncProj: "⇄ Projeden Al",
    btnRunPcb: "▶ Yerleştir, Yönlendir &amp; Denetle",
    pcbLblComp: "Bileşen",
    btnPcbRotate: "↻ 90°",
    pcbTipRotate: "Seçili bileşeni 90° döndür (R)",
    btnPcbApplyMove: "Taşı &amp; Yeniden Yönlendir",
    btnPcbResetLayout: "Yerleşimi Sıfırla",
    btnPcbSaveLayout: "💾 JSON Kaydet",
    btnPcbLoadLayout: "📂 JSON Yükle",
    pcbMsgLayoutSaved: "Yerleşim JSON olarak kaydedildi",
    pcbMsgLayoutLoaded: "Yerleşim JSON dosyasından yüklendi ({n} bileşen)",
    pcbErrLayoutJson: "Geçersiz yerleşim JSON dosyası: {detail}",
    pcbCollisionComp: "⚠ Çakışma: {comp} ↔ {others}",
    pcbCollisionEdge: "⚠ Kart kenarı açıklık ihlali: {comp}",
    btnPcbParts: "🔍 Komponent Ara",
    pcbTipParts: "Komponent ara ve ekle (kart görünümü odaktayken A)",
    partsTitle: "Komponent Ara ve Ekle",
    partsClose: "Kapat (Esc)",
    partsQueryLbl: "Aranan",
    partsQueryPh: "MPN, ad, LCSC no veya kılıf",
    partsSearch: "Ara",
    partsSource: "Kaynak",
    partsSrcAll: "Tüm kaynaklar",
    partsSrcLocal: "Yerel kütüphane",
    partsSrcKicad: "KiCad",
    partsSrcJlc: "JLCSearch (LCSC)",
    partsSrcEasyeda: "EasyEDA/LCSC",
    partsSrcSample: "Sentetik örnek",
    partsKind: "Tür",
    partsKindAny: "Hepsi",
    partsSymbol: "Sembol",
    partsFootprint: "Kılıf",
    partsPkgPh: "örn. SOT-23",
    partsCatAll: "Hepsi",
    partsCatNone: "(kaynakta yok)",
    partsResults: "Arama sonuçları",
    partsShown: "{total} sonuçtan {n} tanesi gösteriliyor",
    partsStockShort: "stok {n}",
    partsSearching: "Aranıyor…",
    partsLoading: "Önizleme yükleniyor…",
    partsFound: "{n} sonuç",
    partsNone: "bulunamadı",
    partsIndexPartial: "dizin kısmi: {n}/{total} kütüphane; aynı aramayı yineleyince sürer",
    partsRetry: "Yeniden dene",
    partsSearchLocal: "Yerel kütüphanede ara",
    partsHintStart: "Aramak için yazıp Enter'a basın. Ağa yalnız siz arama yapınca çıkılır.",
    partsNotFound: "Bulunamadı. Başka bir ad, kılıf veya kaynak deneyin.",
    partsNoResultErr: "Sonuç alınamadı; nedeni yukarıda yazıyor.",
    partsFilteredOut: "{n} sonucun hiçbiri süzgece uymuyor.",
    partsPickHint: "Önizleme için soldan bir sonuç seçin.",
    partsNotInSource: "kaynakta yok",
    partsMpn: "MPN",
    partsManufacturer: "Üretici",
    partsPackage: "Kılıf",
    partsCategory: "Kategori",
    partsDescription: "Açıklama",
    partsLcsc: "LCSC no",
    partsStock: "Stok",
    partsPrice: "Birim fiyat (kaynağın bildirdiği)",
    partsDatasheet: "Datasheet",
    partsCourtyard: "Courtyard",
    partsLicense: "Lisans",
    partsUnit: "Birim",
    partsSkipped: "{n} çizim öğesi önizlemede gösterilmiyor (dosyada duruyor).",
    partsCustomPads: "{n} özel biçimli ped sınır kutusuyla gösteriliyor.",
    partsNotes: "Kaynak notları ({n})",
    parts3d: "3B model",
    parts3dReady: "var ({fmt}, {kb} kB)",
    parts3dAvailable: "kaynakta var; eklerken indirilir",
    parts3dReferenced: "kaynak yalnız dosya adını veriyor, indirilmez: {file}",
    partsCheckOk: "Pin ve pedler uyuşuyor ({pins} pin, {pads} ped)",
    partsCheckPartial: "Pin/ped karşılaştırması yapılamadı",
    partsCheckBad: "Tutarlılık sorunu var",
    partsIssNoPins: "Sembolde pin yok",
    partsIssPinNumber: "Numarasız sembol pini var",
    partsIssNoSymbol: "Sembol kaynakta yok",
    partsIssNoFootprint: "Kılıf kaynakta yok",
    partsIssPadSize: "Ped ölçüsü sıfırdan büyük değil",
    partsIssUnit: "Ölçü mm için şüpheli büyük",
    partsIssDrill: "Delik pedden küçük değil",
    partsIssCourtyard: "Kılıfta courtyard çizimi yok",
    partsIssPinNoPad: "Pedi olmayan pinler",
    partsIssPadNoPin: "Sembolde karşılığı olmayan pedler",
    partsIssThermal: "Isıl ped (eşleştirme dışı)",
    partsAcceptMismatch: "Sorunları gördüm, yine de ekle",
    partsInstall: "İndir ve kütüphaneye ekle",
    partsInstallPlace: "İndir ve Projeye Ekle",
    partsPlace: "Projeye Ekle",
    partsAddBom: "BOM'a ekle",
    partsAdding: "Ekleniyor…",
    partsMsgStored: "Yerel kütüphaneye kaydedildi ({id}); BOM satırı eklendi",
    partsMsgBom: "BOM satırı eklendi ({id})",
    partsBomTitle: "BOM: {rows} satır, {n} adet",
    partsBomEmpty: "BOM boş.",
    partsBomNote: "Liste bu tarayıcıda saklanır.",
    partsBomCsv: "⬇ BOM CSV",
    partsBomRemove: "Satırı sil",
    partsRefs: "Referanslar",
    partsNoPlace: "Kılıf kaynakta yok: bu parça karta yerleştirilemez.",
    partsMsgLibrary: "Yerel kütüphanede: {id}",
    partsBomDocTitle: "Bu belgenin BOM'u: {rows} satır, {n} adet",
    partsBomDocNote: "Karttaki parçalardan üretilir ve belgeyle birlikte kaydedilir.",
    partsQty: "Adet",
    partsValue: "Değer",
    partsConsentTitle: "Sembol ve kılıf için EasyEDA/LCSC onayı gerekir",
    partsConsentCheck: "Koşulları okudum; kullanımım kişisel ve ticari değil",
    partsConsentAccept: "Onayla ve önizle",
    partsConsentUnavailable: "EasyEDA onayı kaydedilemiyor (ayar konumu bulunamadı); bu kaynak kapalı.",
    partsErrEmpty: "aranacak metni yazın",
    partsErrServer: "DetForge sunucusuna ulaşılamıyor",
    partsErrNotFound: "kaynakta bulunamadı",
    partsErrMismatch: "tutarlılık sorunu var; eklemek için onay gerekir",
    partsErrTooLarge: "yanıt boyut sınırını aşıyor",
    partsErrRate: "hız sınırına takıldı; biraz bekleyip yeniden deneyin",
    partsErrUpstream: "kaynak beklenmeyen yanıt verdi",
    partsErrOffline: "çevrimdışı; yerel kütüphane çalışır",
    partsErrConsent: "EasyEDA onayı gerekli",
    partsErrOther: "istek başarısız",
    partsSrcNexar: "Nexar (Octopart)",
    partsSrcDigikey: "DigiKey",
    partsSrcMouser: "Mouser",
    partsSrcManual: "Elle girilen",
    partsSrcKeyNote: "Anahtarlı kaynaklar kotanızı kullanır; yalnız seçildiklerinde aranır.",
    partsKeyOff: "Anahtar olmadığı için kapalı: {list}",
    partsErrKeyMissing: "API anahtarı tanımlı değil",
    partsErrKeyRejected: "API anahtarı kabul edilmedi",
    partsErrInput: "girdi eksik ya da geçersiz",
    partsErrExists: "aynı adlı elle girilmiş parça var",
    partsSnapMagic: "SnapMagic'te ara ↗",
    partsSnapMagicTip: "SnapMagic sitesindeki aramayı yeni sekmede açar; DetForge oradan veri almaz.",
    partsLifecycle: "Yaşam döngüsü",
    partsProductPage: "Ürün sayfası",
    partsParams: "Parametreler ({n})",
    partsSearchOnly: "Bu kaynak yalnız arama ve parametre verir; sembol ve kılıf taşımaz.",
    partsManualOpen: "Elle parça oluştur",
    partsManualFrom: "Datasheet'ten elle oluştur",
    partsManualTitle: "Datasheet'ten elle parça oluşturma",
    partsManualVerify: "Elle doğrulanmalı",
    partsManualVerifyText: "Ped ölçüleri yaklaşık IPC-7351 hesabıdır. Üretimden önce datasheet'teki önerilen ped çizimiyle karşılaştırın.",
    partsManualStep1: "1. Kimlik",
    partsManualStep2: "2. Pin tablosu",
    partsManualStep3: "3. Kılıf ölçüleri",
    partsManualStep4: "4. Denetle ve kaydet",
    partsManualBack: "Geri",
    partsManualNext: "İleri",
    partsManualCancel: "Aramaya dön",
    partsManualReset: "Formu temizle",
    partsManualSave: "Yerel kütüphaneye kaydet",
    partsManualOverwrite: "Var olan parçanın üzerine yaz",
    partsManualName: "Parça adı (zorunlu)",
    partsManualRefdes: "Referans harfi",
    partsManualSheetUrl: "Datasheet bağlantısı",
    partsManualSheetRef: "Datasheet sayfa / tablo / sürüm",
    partsManualPkgName: "Kılıf adı",
    partsManualPinNo: "No",
    partsManualPinName: "Ad",
    partsManualPinType: "Elektriksel tür",
    partsManualPinAdd: "+ Pin ekle",
    partsManualPinDel: "Pini sil",
    partsManualPaste: "Tablodan yapıştır",
    partsManualPasteHint: "Her satır bir pin: numara, ad, tür (sekme, virgül ya da noktalı virgülle ayrılmış). Tür boş kalabilir.",
    partsManualPasteUse: "Pin tablosunu bununla değiştir",
    partsManualPasteBad: "Okunamayan satırlar: {list}",
    partsManualPins: "{n} pin",
    partsManualKind: "Kılıf biçimi",
    partsManualGull: "Dışa bükük bacak (SOIC, SOT, QFP)",
    partsManualNoLead: "Bacaksız (DFN, QFN)",
    partsManualChip: "İki uçlu çip (R, C)",
    partsManualHole: "Delikli (DIP, sıra bağlantı)",
    partsManualDensity: "Yoğunluk düzeyi",
    partsManualDensityA: "A: en büyük ped",
    partsManualDensityB: "B: olağan",
    partsManualDensityC: "C: en küçük ped",
    partsManualPerSide: "Sol/sağ kenarda konum sayısı",
    partsManualPerEnd: "Alt/üst kenarda konum sayısı (0 = iki kenarlı)",
    partsManualColumn: "Bir sütundaki delik sayısı",
    partsManualColumns: "Sütun sayısı",
    partsManualColSpacing: "Sütun aralığı (mm)",
    partsManualDrill: "Delik çapı (mm)",
    partsManualPadDia: "Ped çapı (mm)",
    partsManualSkip: "Bacaksız konumlar (örn. 5)",
    partsManualPitch: "Adım e (mm)",
    partsManualSpan: "L: bacak uçları arası (mm)",
    partsManualSpanEnd: "L alt/üst (boş = aynı)",
    partsManualLeadLen: "T: lehimlenen boy (mm)",
    partsManualLeadWid: "W: bacak genişliği (mm)",
    partsManualBodyX: "Gövde X, en büyük (mm)",
    partsManualBodyY: "Gövde Y, en büyük (mm)",
    partsManualEp: "Isıl ped X × Y (mm, boş = yok)",
    partsManualEpNo: "Isıl ped numarası",
    partsManualMin: "min",
    partsManualMax: "max",
    partsManualOrder: "Konumlar sol üstten başlar, saat yönünün tersine sayılır. Ondalık ayırıcı nokta ya da virgül olabilir.",
    partsManualLand: "Ped hesabı",
    partsManualLandSides: "Sol/sağ: Z {z}, G {g}, X {x} mm",
    partsManualLandEnds: "Alt/üst: Z {z}, G {g}, X {x} mm",
    partsManualGoals: "Hedefler: burun {toe}, topuk {heel}, yan {side}, courtyard {cy} mm; F {f}, P {p} mm",
    partsManualGap: "En dar ped aralığı: {n} mm",
    partsManualUserPads: "Delik ve ped çapı sizin girdiğiniz değerlerdir.",
    partsManualBadNumber: "Sayı değil: {field}",
    panelEnlarge: "Paneli büyüt",
    panelRestore: "Paneli eski boyutuna getir (Esc)",
    pcbTipUndo: "Son taşımayı geri al (Ctrl+Z)",
    pcbTipRedo: "Geri alınanı yinele (Ctrl+Y)",
    pcbTipZoomIn: "Yakınlaştır (+)",
    pcbTipZoomOut: "Uzaklaştır (-)",
    btnPcbFit: "Sığdır",
    pcbLblGrid: "Izgara",
    pcbKeysHint: "tekerlek: yakınlaştır · boş yeri sürükle: kaydır · oklar: 0,5 mm oynat · R: 90° döndür",
    pcbMoveHint: "Bileşenleri kart üzerinde doğrudan fareyle sürükleyin veya koordinat girip yeniden yönlendirin.",
    btnPcbDownloadZip: "⬇ Gerber ZIP",
    btnPcbDownloadKicad: "⬇ KiCad (.kicad_pcb)",
    btnPcbDownloadSvg: "⬇ SVG",
    pcbMsgSynced: "Proje R_f / BW / Q değerleri aktarıldı",
    pcbMsgNoProj: "Aktif projede R_f / BW / Q parametresi yok",
    pcbMsgZipDone: "Gerber + KiCad ZIP indirildi",
    pcbMsgKicadDone: "KiCad (.kicad_pcb) indirildi",
    pcbMsgSvgDone: "Kart SVG indirildi",
    pcbDragTip: "Taşımak için sürükleyin",
    pcbMsgRunFirst: "Önce kartı çalıştırın",
    pcbLayoutTitle: "Kart yerleşimi · hava telleri → yönlendirilmiş bakır",
    pcbLegend: "kırmızı F.Cu · mavi B.Cu · beyaz via · turuncu ped",
    pcbPulseTitle: "TIA çıkış darbesi: ideal vs çıkarılan parazitiklerle",
    pcbPulseTitleFaulty: "DRC ihlalleri (kural, net, ölçülen / gereken)",
    pcbNetsTitle: "Net parazitikleri (iz + via R/L/C)",
    pcbViolTitle: "DRC ihlal listesi",
    pcbGerberTitle: "Üretim çıktıları · RS-274X Gerber + Excellon",
    pcbNote: "Not: Kart, yerleşim ve katman dizilimi yerleşik örneklerdir; parazitikler analitik iz/via modellerinden çıkarılır ve TIA darbesi davranışsal bir modelle hesaplanır. Ölçümle henüz doğrulanmadı.",
    pcbMsgRunning: "Yerleştiriliyor, yönlendiriliyor ve denetleniyor…",
    pcbMsgDone: "Tamamlandı",
    pcbStepPlace: "Yerleşim",
    pcbStepAir: "Hava telleri",
    pcbStepRoute: "Yönlendirme",
    pcbStepDrc: "DRC",
    pcbStepPar: "Parazitikler",
    pcbStepPulse: "Darbe etkisi",
    pcbStepGerber: "Gerber",
    pcbMBoard: "Kart",
    pcbMRouting: "Yönlendirme",
    pcbMDrc: "DRC",
    pcbMDetIn: "det_in neti",
    pcbMTiming: "Zamanlama kayması (2 katman)",
    pcbMTiming4: "4 katman (GND düzlemi)",
    pcbMCoupling: "Geri besleme kuplajı det_in ↔ v_out",
    pcbCntAir: "Hava teli",
    pcbCntCross: "kesişme",
    pcbNetHint: "Bir nete tıklayın: kart üzerinde yalnızca o net vurgulanır (tekrar tıklayınca temizlenir).",
    pcbAdviceTitle: "Yerleşim önerileri (df-pcb kural tabanlı analiz)",
    pcbAdvice2: "Mevcut 2 katmanlı kart",
    pcbAdvice4: "Aynı yerleşim, 4 katman",
    pcbRinging: "Çınlama kenarı dikleştiriyor: yükselme süresi {bare} ns yerine {board} ns. Zamanlama kazancı sayılmaz.",
    pcbAdviceFaulty: "Bu kart DRC'yi göstermek için kasıtlı hatalarla gelir; her kural kodu için ilk ihlal:",
    pcbDrcPass: "GEÇTİ",
    pcbDrcFail: "KALDI",
    pcbErrors: "hata",
    pcbWarnings: "uyarı",
    pcbColNet: "Net",
    pcbColLen: "Uzunluk (mm)",
    pcbColSeg: "Parça",
    pcbColVia: "Via",
    pcbColRule: "Kural",
    pcbColMsg: "Ayrıntı",
    pcbCurveIdeal: "ideal (parazitik yok)",
    pcbCurve2: "2 katman parazitikleri",
    pcbCurve4: "4 katman parazitikleri",
    pcbFiles: "dosya",
    pcbDrillHits: "delik",
    neutFomTitle: "FoM Hesaplayıcı Girdileri (Q_tail / Q_total Değerleri)",
    neutFomHint: "Virgül, boşluk veya yeni satır ile ayrılmış sayılar girin",
    btnNeutFomDemo: "Örnek EJ-309 / CLYC Doldur",
    neutLblFomN: "Nötron Değerleri (örn. EJ-309)",
    neutLblFomG: "Gama Değerleri (örn. CLYC)",
    neutFomPh: "0.41, 0.43, 0.42, ...",
    neutMainTitlePsd: "2B PSD Yoğunluk Haritası (Q_tail / Q_total vs Enerji [MeV])",
    neutSideTitlePsd: "Q_tail / Q_total Projeksiyonu (Nötron vs Gama)",
    neutMainTitleFom: "Nötron vs Gama Dağılımı & FoM Ayrımı",
    neutSideTitleFom: "Gauss Yaklaşımı (μ ± FWHM/2)",
    neutMainTitleMod: "Moderatör Kalınlığına Göre Termal Akı & Fermi Yaşı",
    neutSideTitleMod: "MC vs Analitik Ortalama Nötron Enerjisi [MeV]",
    neutSyntheticNote: "Not: 2B PSD haritası düz [E_min, E_max] enerji spektrumu ve sentetik EJ-309/CLYC darbe şekilleri kullanır; Bonner küresi tepkisi henüz ÖLÇÜLMEDİ.",
    neutMsgRunning: "Nötron & PSD hesaplanıyor…",
    neutMsgDone: "Tamamlandı",
    neutEmpty: "Henüz sonuç yok — “Nötron / PSD Çalıştır”a tıklayın.",
    neutMetricFom: "Ayırım FoM",
    neutMetricNeutron: "Nötron (μ ± σ)",
    neutMetricGamma: "Gama (μ ± σ)",
    neutMetricEvents: "Olay / Izgara",
    neutMetricFlux: "Termal Akı Φ(d_max)",
    neutMetricAge: "Fermi Yaşı (d_max)",
    neutMetricMcMean: "MC / Analitik E(d_max)",
    neutMetricLambda: "Difüzyon Uzunluğu Λ",
    neutAxisEnergy: "Enerji [MeV]",
    neutAxisRatio: "Q_tail / Q_total",
    neutAxisCounts: "Sayım",
    neutAxisDepth: "Kalınlık d [cm]",
    neutAxisFlux: "Termal Akı Φ",
    neutAxisMeanE: "Ortalama E [MeV]",
    neutLgNeutron: "Nötron (EJ-309)",
    neutLgGamma: "Gama (CLYC)",
    neutLgFlux: "Termal Akı Φ(d)",
    neutLgAge: "Fermi Yaşı [cm²]",
    neutLgMc: "MC Ortalama E",
    neutLgAnalytic: "Analitik E₀·e^(-Σ_s·d/2)",
    neutFomUndefined: "Tanımsız (<2 sonlu değer veya FWHM = 0)",
    tabSpectro: "İleri Spektroskopi & N42.42",
    ttlTabSpectro: "İleri Spektroskopi & ANSI N42.42 (df-spectro): etkileşimli pik etiketleme, Bayes izotop tanıma, N42.42 yükle/indir ve Currie MDA tablosu",
    specAdvLblPreset: "Kaynak",
    specAdvPresetCsCo: "Cs-137 + Co-60 (Karışım)",
    specAdvPresetCs: "Cs-137 (661.7 keV)",
    specAdvPresetCo: "Co-60 (1173 / 1332 keV)",
    specAdvPresetEu: "Eu-152 (Çoklu Çizgi)",
    specAdvPresetBa: "Ba-133 (81–356 keV)",
    specAdvPresetAm: "Am-241 (59.5 keV)",
    specAdvPresetNorm: "NORM (K-40 + Th-232 + Ra-226)",
    specAdvPresetBg: "Yalnız Arka Plan (Yanlış Alarm Testi)",
    specAdvLblPeakCounts: "Pik Sayımı",
    specAdvLblBgCounts: "Arka Plan",
    specAdvLblCompton: "Compton",
    specAdvLblSeed: "Seed",
    btnRunSpectro: "▶ Spektrum Analiz Et",
    specAdvScaleLin: "Ölçek: Lin",
    specAdvScaleLog: "Ölçek: Log",
    specAdvLblTol: "±Tol (keV)",
    specAdvLblEff: "Verim ε",
    specAdvLblLive: "Canlı Süre (s)",
    specAdvLblArea: "Alan (cm²)",
    specAdvLblHypermet: "Hypermet EMG Uyum",
    specAdvLblAutoCal: "Oto Kalibrasyon (Cs/Co)",
    btnSpectroUpload: "↑ Spektrum (.csv/.mca/.spe/.chn)",
    btnSpectroN42Upload: "↑ N42.42 Yükle",
    btnSpectroN42Download: "↓ N42.42 İndir",
    btnSpectroN42Parse: "XML Doğrula",
    specAdvSpecTitle: "Gama Spektrumu & Etkileşimli Pik Etiketleme",
    specAdvSpecHint: "Pik seçmek için grafiğe veya tabloya tıklayın",
    specAdvLgCounts: "Ham Sayım",
    specAdvLgSmooth: "SG Düzgün",
    specAdvLgPeaks: "Pik",
    specAdvLgCompton: "Compton / Geri Saçılma",
    specAdvConfTitle: "İzotop Güven Çubukları (Bayes Sonsal Olasılığı)",
    specAdvConfThreshold: "Eşik: %50",
    specAdvPeaksTitle: "Etkileşimli Pik Etiketleme Tablosu",
    specAdvPeaksHint: "Satıra tıklayarak piki seçin; izotop veya özel etiket atayın",
    specAdvLblSelectedPeak: "Seçili:",
    specAdvPeakNone: "—",
    specAdvLblAssignIso: "İzotop",
    specAdvIsoCustom: "Özel / Serbest",
    specAdvLblCustomLabel: "Etiket",
    specAdvPhCustomLabel: "örn. Cs-137 (662)",
    btnSpectroApplyLabel: "Etiketi Uygula",
    btnSpectroClearLabels: "Sıfırla",
    specAdvColIdx: "#",
    specAdvColEnergy: "Enerji [keV]",
    specAdvColArea: "Alan [sayım]",
    specAdvColFwhm: "FWHM [keV]",
    specAdvColFit: "Hypermet",
    specAdvColLabel: "Etiket / İzotop",
    specAdvColCompton: "Compton / Geri Saçılma [keV]",
    specAdvMdaTitle: "Currie MDA Tablosu (1968, %95 Güven)",
    specAdvMdaHint: "L_C = 1.645√(2B) · L_D = 2.71 + 4.65√B",
    specAdvColIso: "İzotop",
    specAdvColYield: "Verim I_γ",
    specAdvColBg: "Arka Plan B",
    specAdvColStatus: "Durum",
    specAdvN42Title: "ANSI N42.42 XML (Çift Yönlü)",
    specAdvN42Hint: "İçe aktarmak için düzenleyin veya dosya yükleyin",
    specAdvN42Ph: "<N42_42_Spectra source=\"DetForge\">...</N42_42_Spectra>",
    specAdvSyntheticNote: "Not: Varsayılan spektrum sentetik Poisson + Klein–Nishina Compton modelidir; mutlak H*(10) ve gerçek dedektör N42.42 doğrulaması saha kalibrasyonu gerektirir (gerçek deneysel spektrum henüz ÖLÇÜLMEDİ).",
    specAdvMsgRunning: "Spektroskopi ve N42.42 analizi çalışıyor…",
    specAdvMsgDone: "Tamamlandı",
    specAdvEmpty: "Henüz sonuç yok — “Spektrum Analiz Et”e tıklayın.",
    specAdvAlarmOk: "✓ Güvenilir İzotop Tanıması: {iso} (sonsal %{pct}, eşik ≥ %{thr}).",
    specAdvAlarmWarn: "⚠ Yanlış Alarm / Zayıf Sinyal: en yüksek sonsal %{pct} < %{thr} eşiği (yalnız arka plan veya belirsiz pik).",
    specAdvAlarmImport: "✓ N42.42 XML içe aktarıldı ({source}): {n} izotop kaydı doğrulandı.",
    specAdvMetricTopIso: "En Olası İzotop",
    specAdvMetricPeaks: "Bulunan Pikler",
    specAdvMetricAlarm: "Tanıma / Yanlış Alarm",
    specAdvMetricDose: "Ortam Doz Hızı H*(10)",
    specAdvMetricMda: "Birincil Currie MDA",
    specAdvStatusDetected: "Tespit (> L_C)",
    specAdvStatusBelowLc: "< L_C",
    specAdvStatusFalseAlarm: "Yanlış Alarm",
    specAdvStatusConfident: "Güvenilir",
    specAdvFitYes: "EMG ✓",
    specAdvFitNo: "Gauss",
    specAdvUnlabeled: "Etiketsiz",
    specAdvAxisEnergy: "Enerji [keV]",
    specAdvAxisCounts: "Sayım / Kanal",
    specAdvAxisLogCounts: "log₁₀(Sayım + 1)",
    specAdvAxisPosterior: "Bayes Sonsal Olasılığı [%]",
    specAdvN42RoundtripOk: "✓ N42.42 gidiş-dönüş doğrulandı",
    specAdvN42RoundtripWarn: "⚠ N42.42 gidiş-dönüş uyuşmazlığı",
    specAdvN42Imported: "N42.42 yüklendi",
    specAdvN42Exported: "N42.42 indirildi",
    specAdvN42EmptyXml: "Doğrulamak için geçerli N42.42 XML yapıştırın veya yükleyin.",
    specAdvSelectPeakFirst: "Önce grafikten veya tablodan bir pik seçin.",
    specAdvAlarmMix: "✓ Çoklu İzotop Karışımı Tespit Edildi: {pair} (toplam sonsal %{sum} ≥ %{thr}).",
    specAdvStatusMixture: "Karışım",
    catGeo: "Geometri & Fizik",
    catElec: "Elektronik & DAQ",
    catSpec: "Spektroskopi & MCA",
    catAdv: "İleri Motorlar",
    catStudy: "Tarama & Kalibrasyon",
    catTools: "Analiz & Araçlar",
    catAll: "Tümü (22)",
    ttlCatAll: "Tüm 22 sekmeyi birlikte göster / yalnız aktif kategoriyi göster",
    ttlExpModel: "Erken aşama model; deneysel ölçümlerle henüz doğrulanmadı.",
    cadExpNote: "Parametrik CAD özellik ağacı ve CSG işlemleri deneysel aşamadadır.",
    btnInspectorHide: "Ayarlar",
    ttlInspectorToggle: "Ayarlar panelini gizle / göster",
    msgRootNoFile: "Henüz Geant4 step2_hits.root dosyası yok — önce Doğruluk → LOD-1 veya LOD-2 ile bir koşu yapın ya da geçerli .root yolu girin.",
    msgSpecOnePoint: "1-nokta orantılı ölçekleme (0 → {kev} keV) ile analiz tamamlandı.",
    anTplLightCollectionTitle: "Işık toplama verimi ve fotoelektron istatistiği",
    anTplLightCollectionDesc: "Olay başına üretilen optik foton ve fotoelektron sayılarından ışık verimini (foton/keV), fotoelektron verimini (p.e./keV) ve toplam algılama verimini (p.e./foton = ışık toplama × PDE) etkileşim türüne göre hesaplar; projedeki optik toplama verimiyle etkin PDE'yi ayırır. Fotopik olaylarında p.e. sayısının Poisson sınırını (2.355/√N) ve fazlalık gürültü faktörünü ölçülen çözünürlükle karşılaştırır.",
    anTplMcaCalibrationTitle: "MCA enerji kalibrasyonu (mV → keV)",
    anTplMcaCalibrationDesc: "Olay başına darbe yüksekliği ile biriken enerji arasındaki ilişkiyi doğrusal ve ikinci dereceden fit eder (kırpılmış olaylar hariç); kazanç, ofset, integral doğrusalsızlık ve artıkları raporlar. Ölçümdeki gibi bilinen çizgilerle (varsayılan: kaynak enerjisi fotopiki + orijin) iki noktalı kalibrasyonu da hesaplayıp karşılaştırır ve keV ölçekli spektrum üretir.",
    anTplPhotopeakFwhmTitle: "Fotopik Gauss fiti ve enerji çözünürlüğü (FWHM)",
    anTplPhotopeakFwhmDesc: "MCA spektrumunda en yüksek enerjili belirgin tepeyi bulur; olay başına darbe yüksekliklerini σ başına sabit kutu sayısıyla yeniden histogramlayıp Gauss + doğrusal arka plan ile fit eder (Poisson ağırlıklı, pencere fite göre üç kez güncellenir); ortalama, σ, FWHM, çözünürlük (FWHM/ortalama), belirsizlikler ve χ²/ndf raporlar, motorun kendi fitiyle karşılaştırır.",
    anTplPulseShapeTitle: "Darbe şekli: yükselme/düşme süresi ve CFD zamanlama",
    anTplPulseShapeDesc: "Örnek dalga biçiminden taban çizgisi, genlik, %10–90 yükselme ve %90–10 düşme süresi, eşik üstü süre (ToT), önde kenar ve gecikmeli-zayıflatılmış CFD sıfır geçiş zamanını hesaplar; geçişteki eğimden gürültü başına zaman titreşimini (ns/mV) verir. Olay başına τ_rise/τ_fall dağılımlarını da çizer.",
    anTplSweepCompareTitle: "Sweep karşılaştırma grafikleri",
    anTplSweepCompareDesc: "Bir parametre taramasının noktalarını (fotopik konumu, FWHM, çözünürlük, ortalama yük, kırpılan olaylar) parametreye karşı çizer; her nokta için log-log duyarlılığı (d ln y / d ln x) hesaplar, kırpılmayan noktalar arasında en iyi çözünürlüğü işaretler. COMPARE_RUNS ile aynı parametrenin başka sweep run'larını aynı grafiklere bindirir.",
    anTplSetPhotopeakWindowKev: "Fotopik olayları: |E − E_kaynak| < pencere (varsayılan 5 keV)",
    anTplSetLinesKev: "Kalibrasyon çizgileri (keV); boşsa kaynak enerjisi kullanılır",
    anTplSetBinKev: "keV spektrumu kutu genişliği (varsayılan 5)",
    anTplSetClipMargin: "Ray değerinin bu oranından büyük tepe değerleri kırpılmış sayılır (varsayılan 0.995)",
    anTplSetWindowSigma: "Fit penceresi: tepe ± WINDOW_SIGMA·σ (varsayılan 2.5)",
    anTplSetMinPeakFraction: "Tepe adayı en az bu kadar yüksek olmalı (en yüksek kutuya oranla, varsayılan 0.2)",
    anTplSetBinsPerSigma: "Fit histogramının σ başına kutu sayısı (varsayılan 4); sonuç projenin MCA kutu sayısından bağımsızdır",
    anTplSetCfdFraction: "CFD zayıflatma oranı f (varsayılan 0.3)",
    anTplSetCfdDelayNs: "CFD gecikmesi; boşsa (None/≤0) ölçülen yükselme süresi kullanılır",
    anTplSetLeThresholdMv: "Önde kenar ve ToT eşiği (varsayılan genliğin %5'i)",
    anTplSetCompareRuns: "Bindirilecek başka sweep run id'leri (aynı runs/ dizininden), varsayılan boş",
    anTplSetLogX: "Parametre ekseni logaritmik mi (varsayılan: değerler 10 kattan fazla yayılıyorsa)",
    anTplSetMaxNearRailPct: "Tepelerin bu yüzdesinden fazlası raya yakınsa nokta kırpılmış sayılır (varsayılan 1)",
    ftTitle: "Desteklenen dosya türleri",
    ftLoading: "yükleniyor…",
    ftColType: "Tür",
    ftColExt: "Uzantı",
    ftColUsage: "Kullanım",
    ftColNote: "Not / örnek",
    ftUnsupported: "desteklenmiyor",
    ftFooterNote: "Desteklenmeyen dosya yüklenirse hata mesajı bu listeyi gösterir. Ayrıntı: docs/manual/dosya-turleri.md",
    ftLoadFailed: "Liste alınamadı (sunucu çalışıyor mu?).",
    geoShapeLabel: "Şekil",
    geoUnitLabel: "Birim",
    shieldApertureTitle: "Boş = tam plaka",
    msgHwCsvLoaded: "✓ Donanım CSV yüklendi: {name}",
    msgCatalogAdded: "✓ Kataloğa eklendi: {id} ({path})",
    hwHvPlateauCsv: "HV Plato CSV",
    aboutChangelogMissing: "CHANGELOG.md bulunamadı.",
    aboutChangelogEmpty: "(boş)",
    aboutVersionLoadFailed: "Sürüm bilgisi alınamadı (sunucu çalışıyor mu?).",
    ucmpTitle: "Ölçümümü karşılaştır",
    ucmpExpNote: "Deneysel nitel karşılaştırma akışı: yüklenen ölçüm dosyası fit girdisi olarak kullanılmaz; kurulum bilgileri eksikse kapı kapalı kalır.",
    ucmpBtnRun: "▶ Ölçümümü Karşılaştır",
    ucmpBtnRunning: "⏳ Karşılaştırılıyor…",
    ucmpBtnFile: "📂 Ölçüm Dosyası Yükle",
    ucmpNoFile: "Dosya seçilmedi (.csv, .mca, .json, .n42, .chn)",
    ucmpLblRun: "Simülasyon Koşusu",
    ucmpNoRuns: "— arşivlenmiş çalışma yok —",
    ucmpLblRole: "Veri Rolü",
    ucmpRoleCalib: "Ayar (kalibrasyon)",
    ucmpRoleVal: "Sınama (doğrulama)",
    ucmpLblStudyId: "Çalışma ID",
    ucmpPhStudyId: "varsayılan",
    ucmpLblPreset: "Kurulum",
    ucmpPresetActive: "Aktif proje kurulumu",
    ucmpPresetLyso: "LYSO 3×3×20 mm + SiPM (29.5 V, 21 °C)",
    ucmpPresetNai: "NaI(Tl) + PMT (950 V, 22 °C)",
    ucmpPresetLabr3: "LaBr₃:Ce + SiPM (55 V, 20 °C)",
    ucmpPresetCustom: "Özel kurulum",
    ucmpLblCrystal: "Kristal",
    ucmpPhCrystal: "örn. LYSO 3x3x20 mm",
    ucmpLblSensor: "Sensör",
    ucmpPhSensor: "örn. SiPM 3x3 mm",
    ucmpLblBias: "Gerilim [V]",
    ucmpLblTemp: "Sıcaklık [°C]",
    ucmpLblElec: "Elektronik",
    ucmpPhElec: "opsiyonel (ör. Fast TIA)",
    ucmpLblNorm: "Normalizasyon",
    ucmpNormArea: "Alan (integral)",
    ucmpNormPeak: "Tepe yüksekliği",
    ucmpNormLs: "En küçük kareler (χ²)",
    ucmpNormLive: "Canlı süre oranı",
    ucmpNormNone: "Ölçeksiz (1.0×)",
    ucmpLblAlign: "Fotopik hizala",
    ucmpStatusIdle: "Ölçüm dosyası yükleyin, kurulumu ve veri rolünü (ayar/sınama) seçip Karşılaştır'a basın.",
    ucmpNeedFile: "Önce bir ölçüm dosyası seçin (.csv, .mca, .json, .n42, .chn).",
    ucmpNeedRun: "Arşivlenmiş simülasyon koşusu bulunamadı; önce 'Çalışmayı Hesapla' ile bir çalışma üretin.",
    ucmpOverlayTitle: "Üst Üste Spektrum (Ölçüm vs Ölçekli Simülasyon)",
    ucmpResidTitle: "Artık Grafiği: (Ölçüm − Simülasyon) / σ [σ]",
    ucmpSynthBanner: "⚠ SENTETİK ÖRNEK VERİ — ÖLÇÜM DEĞİL (NOT A MEASUREMENT): Bu dosya sentetik örnek veri olarak işaretlidir; gerçek ölçüm değildir ve bağımsız sınama etiketi verilmez.",
    ucmpGateClosed: "⛔ Karşılaştırma kapısı kapalı — eksik veya geçersiz kurulum alanları:",
    ucmpSplitIndep: "✓ Bağımsız sınama (bağımsız sınama): Bu dosya ayar verisiyle örtüşmüyor ve sentetik değil.",
    ucmpSplitCalib: "ℹ Veri rolü: Ayar (kalibrasyon) olarak kaydedildi (SHA-256 sızıntı denetimi etkin).",
    ucmpSplitLeak: "⚠ VERİ SIZINTISI TESPİT EDİLDİ (bağımsız sınama değil):",
    ucmpSplitValNote: "ℹ Veri rolü: Sınama (doğrulama) — sentetik veri veya uyarı nedeniyle bağımsız sınama etiketi verilmedi.",
    ucmpMetricChi2: "Uyum İyiliği (χ²/ndf)",
    ucmpMetricPeak: "Tepe Farkı (Δμ = Ölçüm − Sim; artıkla aynı işaret)",
    ucmpMetricFwhm: "FWHM Farkı (ΔFWHM = Ölçüm − Sim)",
    ucmpMetricAudit: "Veri Rolü & Ölçek",
    ucmpAxisCounts: "Sayım [adet]",
    ucmpAxisLogCounts: "log₁₀(Sayım+1)",
    ucmpAxisPull: "Artık (Ölçüm−Sim)/σ [σ]",
    ucmpEmptyOverlay: "Ölçüm dosyası yükleyip ▶ Ölçümümü Karşılaştır'a basın",
    ucmpEmptyResid: "Karşılaştırma sonrası artık grafiği (O−E)/σ burada çizilir",
    ucmpLblUserCompare: "Ölçüm Karşılaştırma",
    ucmpDone: "Karşılaştırma tamamlandı",
    ucmpBtnExportJson: "⬇ Rapor JSON",
    ucmpBtnExportHtml: "⬇ Rapor HTML",
    ucmpExportNeedCompare: "Rapor dışa aktarmak için önce bir karşılaştırma çalıştırın.",
    ucmpExportedJson: "Karşılaştırma raporu JSON olarak indirildi",
    ucmpExportedHtml: "Karşılaştırma raporu HTML olarak indirildi",
    ucmpLblReportExport: "Rapor Dışa Aktarma",
    uqMcaTitle: "Belirsizlik Bütçesi (Enerji FWHM)",
    uqBtnOpenDetail: "Detaylı Bütçe (Opt & UQ) →",
    uqBudgetTitle: "Belirsizlik Bütçesi",
    uqExpNote: "Deneysel belirsizlik yayılımı (Sobol/MC): kaynağı belirtilmeyen girdiler otomatik olarak \"varsayım\" etiketi alır; sonuçlar henüz gerçek laboratuvar ölçümleriyle doğrulanmadı.",
    uqBtnSync: "⇄ Aktif Çalışmadan Al",
    uqBtnReset: "Varsayılanlar",
    uqBtnRun: "▶ Belirsizlik Bütçesi Hesapla",
    uqBtnRunning: "⏳ Hesaplanıyor…",
    uqLblObs: "Sonuç",
    uqObsFwhm: "Enerji FWHM [%]",
    uqObsLce: "LCE — Işık Toplama Verimi [%]",
    uqObsCtr: "CTR — Zamanlama Çözünürlüğü [ps]",
    uqObsEff: "Algılama Verimi [%]",
    uqLblSampling: "Örnekleme",
    uqLblSamples: "Örnek (N)",
    uqLblStatCounts: "İstatistik Sayım",
    uqLblRho: "Korelasyon ρ",
    uqStatusIdle: "Sonuç ve girdi belirsizliklerini düzenleyip Hesapla'ya basın.",
    uqColParam: "Girdi Parametresi",
    uqColNominal: "Nominal",
    uqColUnc: "± Belirsizlik",
    uqColDist: "Dağılım",
    uqColSource: "Belirsizlik Kaynağı",
    uqDistNormal: "Normal (1σ)",
    uqDistUniform: "Düzgün (±a)",
    uqDistTriangular: "Üçgen (±a)",
    uqSrcDatasheet: "veri sayfası",
    uqSrcUser: "kullanıcı",
    uqSrcAssumption: "varsayım",
    uqSrcUnspecified: "belirtilmedi (→ varsayım)",
    uqSrcStat: "istatistik",
    uqAutoTag: "oto",
    uqChartTitle: "Belirsizlik Katkı Çubuk Grafiği (Toplam Varyans Payı [%])",
    uqBreakdownTitle: "Bileşen Sıralaması & Kaynak Etiketleri (Sobol)",
    uqColContrib: "Bileşen",
    uqColSourceShort: "Kaynak",
    uqColShare: "Pay [%]",
    uqAxisShare: "Toplam Varyans Payı [%]",
    uqAxisContrib: "Bileşen",
    uqKpiResult: "Değer ± Toplam Belirsizlik (1σ)",
    uqKpiCi: "Güven Aralıkları (%68 / %95)",
    uqKpiDecomp: "İstatistik vs Parametre Ayrımı",
    uqKpiDominant: "Baskın Katkı & Kaynak Denetimi",
    uqStatLabel: "İstatistik (sonlu sayım)",
    uqNoneLabel: "Yok",
    uqEmptyChart: "Katkı çubuk grafiği için ▶ Belirsizlik Bütçesi Hesapla'ya basın",
    uqEmptyTable: "Henüz belirsizlik bütçesi hesaplanmadı.",
    uqDone: "Belirsizlik bütçesi hesaplandı",
    uqLblBudget: "Belirsizlik Bütçesi",
    uqBannerAssumed: "⚠ Kaynak denetimi: {assumed} girdi \"varsayım\" etiketli ({unspec} tanesi kaynak belirtilmediği için otomatik atandı).",
    uqBannerVerified: "✓ Kaynak denetimi: Tüm girdi belirsizlikleri veri sayfası veya kullanıcı kaynağı ile etiketlendi (varsayım yok).",
    uqMcaNoteFmt: "%95 CI: [{lo}, {hi}] % · Baskın: {dom} · Varsayım etiketli girdi: {assumed} (otomatik: {unspec})",
    uqSyncedFromRun: "Aktif çalışmadan nominal değerler aktarıldı.",
    uqNoRunToSync: "Aktarılacak aktif çalışma veya fit yok; hesap yapılmadı. Demo girdi için onay kutusunu işaretleyin.",
    uqLblDemoMode: "Demo girdi (ölçüm değil)",
    uqBtnDemoPreset: "Demo Girdileri",
    uqBtnExportJson: "⬇ JSON",
    uqBtnExportPng: "⬇ PNG",
    uqDemoTag: "demo girdi, ölçüm değil",
    uqDemoBanner: "⚠ DEMO GİRDİ, ÖLÇÜM DEĞİL: bu sonuç örnek değerlerle hesaplandı; bir ölçümü veya aktif koşuyu temsil etmez.",
    uqNoSource: "Hesap yapılmadı: aktif koşu/fit yok. Önce koşu üretip 'Aktif Çalışmadan Al' deyin veya demo girdiyi açıkça seçin.",
    uqErrNominal: "Geçersiz nominal ({name}): sonlu ve ≥ 0 olmalı.",
    uqErrUnc: "Geçersiz belirsizlik ({name}): sonlu ve ≥ 0 olmalı.",
    uqErrRho: "Geçersiz korelasyon ρ: 0 ile 0,95 arasında olmalı.",
    uqErrNoRows: "Girdi tablosu boş.",
    uqEmptyParams: "Girdi yok: Aktif Çalışmadan Al veya Demo Girdileri kullanın.",
    uqSyncNoGain: "Sensör kazancı katalogda yok; senkronizasyon yapılmadı.",
    ucmpBiasWarnUnit: "Gerilim birimi projeden okunamadı (V / kV / mV beklenir); alan boş bırakıldı, Volt olarak elle girin.",
    ucmpTempWarnUnit: "Sıcaklık birimi projeden okunamadı (K / °C ayırt edilemiyor); alan boş bırakıldı, elle girin.",
    ucmpTempWarnRange: "Proje sıcaklığı 200–400 K aralığı dışında ({k} K); reddedildi, alan boş.",
    ucmpTempWarnMissing: "Projede T_op bulunamadı; sıcaklık boş bırakıldı.",
    ucmpSetupWarnMissing: "Eksik kurulum alanları boş bırakıldı: {fields}. Kapı bunlar girilene kadar kapalı kalır.",
    uqP_photopeak_mv: "Fotopik konumu",
    uqP_baseline_noise_rms_mv: "Taban gürültüsü (RMS)",
    uqP_mean_charge_pc: "Ortalama darbe yükü",
    uqP_sensor_gain: "Sensör kazancı",
    uqP_excess_noise_factor: "Fazlalık gürültü faktörü (ENF)",
    uqP_r_intrinsic_pct: "İçsel çözünürlük (R_intr)",
    uqP_reflectivity: "Sargı yansıtıcılığı",
    uqP_coupling_eff: "Optik kuplaj verimi",
    uqP_area_fraction: "Sensör alan kesri",
    uqP_length_mm: "Kristal uzunluğu",
    uqP_atten_length_mm: "Optik sönümleme uzunluğu",
    uqP_n_pe: "Fotoelektron sayısı (N_pe)",
    uqP_tau_rise_ns: "Yükselme süresi (τ_rise)",
    uqP_tau_decay_ns: "Sönüm süresi (τ_decay)",
    uqP_sptr_ps: "Tek foton SPTR",
    uqP_elec_jitter_ps: "Elektronik jitter",
    uqP_geom_eff: "Geometrik verim",
    uqP_mu_per_cm: "Zayıflatma katsayısı (μ)",
    uqP_thickness_cm: "Dedektör kalınlığı",
    uqP_photofraction: "Fotopik kesri",
    uqP_live_fraction: "Canlı süre kesri",
    valStTitle: "Doğrulama Durumu (Kayıtlı Ölçüm Sınamaları)",
    valStReadOnly: "salt okunur JSON",
    valStBtnRefresh: "↻ Yenile",
    valStNote: "Depodaki kayıtlı doğrulama JSON dosyalarından salt okunur okunur. FAIL, NOT_EVALUATED ve okunamayan kayıtlar gizlenmez ve varsayılan olarak üstte listelenir. Ayar verisi ile bağımsız sınama ayrı gösterilir; toplam başarı yüzdesi hesaplanmaz.",
    valStSplitAll: "Tümü",
    valStSplitIndep: "Bağımsız sınama",
    valStSplitCalib: "Ayar verisi",
    valStSplitCode: "Kod / analitik",
    valStSplitMixed: "Ayar + sınama (karma)",
    valStColName: "Model / Sınama",
    valStColVerdict: "Durum",
    valStColSplit: "Veri Türü",
    valStColBlind: "Körlük",
    valStColDoi: "Kaynak DOI",
    valStColCriterion: "Ölçüt",
    valStColResult: "Sonuç",
    valStLoading: "Doğrulama kayıtları yükleniyor…",
    valStLoadErr: "Doğrulama JSON kayıtları okunamadı",
    valStUnreadable: "okunamadı",
    valStUnreadableWarn: "⚠ {n} doğrulama JSON dosyası eksik veya bozuk (okunamadı); hiçbiri PASS sayılmadı.",
    valStBlindYes: "Kör (ön kayıtlı)",
    valStBlindMixed: "Kör (FAIL) + post-hoc",
    valStBlindNo: "Kör değil (post-hoc)",
    valStBlindUnknown: "Belirtilmedi",
    valStSumFail: "FAIL",
    valStSumNotEval: "NOT_EVALUATED",
    valStSumUnreadable: "Okunamadı",
    valStSumPass: "PASS",
    valStSumTotal: "Kayıt",
    valStSumIndep: "Bağımsız",
    valStSumCalib: "Ayar",
    valStSumMixed: "Karma",
    valStSumCode: "Kod/Analitik",
    valStNoDoi: "DOI yok",
    valStEmptyFilter: "Bu veri türü filtresinde kayıt yok.",
    btnThemeDark: "☾ Koyu",
    btnThemeLight: "☀ Açık",
    ttlThemeToggle: "Açık / koyu tema değiştir",
    btnHelpMenu: "? Yardım ▾",
    ttlHelpMenu: "Yardım ve hızlı başlangıç turu",
    popHelpTitle: "Yardım & Kısayollar",
    btnStartTour: "🧭 Başlangıç Turunu Aç",
    btnHelpQuickSearch: "🔎 Sekme Ara (Ctrl+K)",
    catBasic: "Temel (6)",
    ttlCatBasic: "Temel çalışma sekmeleri",
    btnTabSearch: "🔎 Ctrl+K",
    ttlTabSearch: "Sekme ara ve git (Ctrl+K)",
    lblRecentTabs: "Son kullanılan:",
    tabSearchTitle: "Sekmeye Git (Ctrl+K)",
    phTabSearch: "Sekme adı, kategori veya anahtar yazın (örn. MCA, PCB, kalibrasyon)...",
    tabSearchHint: "↑/↓ ile seçin · Enter ile gidin · Esc ile kapatın",
    tabSearchRecent: "son",
    tabSearchNoMatch: "Eşleşen sekme bulunamadı.",
    btnTourSkip: "Atla",
    btnTourPrev: "← Geri",
    btnTourNext: "İleri →",
    btnTourDone: "Bitir ✓",
    tourStep1Title: "1. Proje veya Örnek Seçin",
    tourStep1Body: "Üst çubuktaki Proje veya Galeri menüsünden bir dedektör kurulumu açabilir ya da kendi dosyanızı sürükleyip bırakabilirsiniz.",
    tourStep2Title: "2. Model Ağacı ve Ayarlar",
    tourStep2Body: "Sol panelde geometri, sintilatör, kaynak, sensör ve elektronik düğümlerini seçip parametreleri düzenleyebilirsiniz.",
    tourStep3Title: "3. Çalışmayı Hesaplayın",
    tourStep3Body: "Çalışmayı Hesapla düğmesiyle ışınım aktarımı, SPICE darbe yanıtı ve MCA spektrumunu tek tıklamayla güncelleyin.",
    tourStep4Title: "4. Temel / Tümü Sekmeleri ve Ctrl+K",
    tourStep4Body: "Temel görünüm sık kullanılan 6 sekmeyi gösterir; Tümü (22) tüm sekmeleri açar, son kullandıklarınız üstte görünür ve Ctrl+K ile doğrudan arama yapabilirsiniz.",
    tourStep5Title: "5. Tema, Dil ve Yardım",
    tourStep5Body: "Sağ üstten TR/EN dilini veya açık/koyu temayı değiştirebilir, bu turu istediğiniz zaman Yardım menüsünden yeniden açabilirsiniz.",
    cfStripLabel: "Akış",
    cfStepDetector: "Dedektör",
    cfStepPreamp: "Ön yükselteç",
    cfStepBoard: "Kart",
    cfStepResult: "Sonuç",
    cfStaleBadge: "Eskidi",
    cfStripIdle: "Dedektörden karta tek akış",
    cfStripRunning: "Zincir hesaplanıyor…",
    cfStripStaleBoard: "Kart değişti · Sonuç eskidi",
    cfStripStaleInputs: "Girdiler değişti · Sonuç eskidi",
    cfStripDoneBoard: "{net}: CTR {bare} → {board} ps · t_r {rise} ns",
    cfStripDoneBare: "Kartsız CTR {ctr} ps · t_r {rise} ns",
    cfStripDoneGeneric: "Zincir hesaplandı",
    cfBtnRun: "▶ Hesapla",
    cfBtnRunning: "⏳ Hesaplanıyor…",
    cfBtnRefresh: "↻ Yenile",
    cfBtnRecompute: "↻ Yeniden Hesapla",
    cfBtnRefreshNow: "↻ Şimdi Yenile",
    cfBtnRefreshResult: "↻ Sonucu Yenile",
    cfBtnToResult: "Sonuca Git →",
    cfBtnRunToResult: "▶ Hesapla ve Sonuca Git",
    cfBtnCloseTtl: "Akış görünümünü kapat",
    cfBoardSrcPulse: "Darbe ← Adım 2 (Ön yükselteç)",
    cfBoardDocLoading: "Kart ← PCB Editörü",
    cfBoardDocInfo: "Kart ← PCB Editörü: {name} ({parts} parça, {tracks} iz)",
    cfBoardDocNotLoaded: "Kart ← PCB Editörü (henüz yüklenmedi)",
    cfLblInputNet: "Giriş neti",
    cfLblIncludeBoard: "Kartı kat",
    cfBoardStaleMsg: "Kart değişti · Sonuç eskidi",
    cfDetTitle: "1 · Dedektör (Kristal + SiPM + Bağlama)",
    cfDetSrcDefault: "Girdi kaynağı: Aktif proje (.dfproj.json) ve bileşen kataloğu (df-catalog)",
    cfDetSrcNamed: "Girdi kaynağı: Aktif proje ({project}) ve bileşen kataloğu (df-catalog)",
    cfNoProjectName: "proje yok",
    cfBtnSyncProj: "⇄ Aktif Projeden Al",
    cfBtnOpenDetSettings: "Model Ağacında Aç",
    cfBtnNextPreamp: "Ön yükselteç →",
    cfCardCrystal: "Sintilatör Kristal",
    cfCardSensor: "SiPM Algılayıcı",
    cfCardCoupling: "Bağlama ve Kaynak",
    cfSrcProj: "Proje",
    cfSrcCatalog: "Katalog",
    cfSrcCustom: "Akış ayarı",
    cfSrcDefault: "Varsayılan içerir",
    cfNoteDefaults: "Projede olmayan alanlar varsayılanla dolduruldu, kontrol edin: {fields}.",
    cfNoteEventsClamped: "Projedeki olay sayısı ({project}) bu zincirin sınırı dışında; {used} kullanıldı.",
    cfSrcStep1: "Adım 1 → 2",
    cfLblCrystal: "Bileşen",
    cfLblSensor: "Bileşen (SiPM)",
    cfLblBias: "Besleme V_bias (V)",
    cfLblTemp: "Sıcaklık T (K)",
    cfLblLce: "Optik toplama verimi (0–1)",
    cfLblEnergy: "Enerji (keV)",
    cfLblEvents: "Olay sayısı",
    cfCatRefPrefix: "Katalog",
    cfOpticNotMeasuredNote: "Optik geçiş süresi bu zincirde ÖLÇÜLMEDİ.",
    cfNoteBoxApproximation: "Aktif proje kutu dışı kristal kullanıyor; bu uç kutu boyutları (X×Y×Z) alır.",
    cfNoteSipmRequired: "Aktif projedeki algılayıcı ({projSensor}) SiPM değil; bu zincir için katalogdan {picked} seçildi.",
    cfPreTitle: "2 · Ön yükselteç (Davranışsal TIA)",
    cfPreSrcLine: "Girdi: Adım 1 (Dedektör tek hücre yükü, df-engine-lod0) + Aktif proje elektronik ayarları → df-spice-chain",
    cfBtnPrevDet: "← Dedektör",
    cfBtnOpenElec: "Elektronik Ayarları",
    cfBtnNextBoard: "Kart (PCB) →",
    cfCardPreamp: "TIA Parametreleri",
    cfPreNoiseNote: "Isıl gürültü geri besleme direncinden (df-engine-lod0 4_electronics) hesaplanır; yükselteç gerilim gürültüsü ve kartın gürültüye etkisi ÖLÇÜLMEDİ.",
    cfCardUpstreamDet: "Adım 1'den Gelen Girdiler",
    cfUpChargeOrigin: "Tek hücre yükü",
    cfUpChargeEngine: "df-engine-lod0 (3_sensor: SiPM kazancı × e)",
    cfResTitle: "4 · Sonuç — Kartsız ve Kartlı Karşılaştırma",
    cfResProvIdle: "Girdi: Adım 1 (Dedektör) → Adım 2 (Ön yükselteç) → Adım 3 (Kart) → zincir motoru",
    cfResProvFilled: "Girdi: {crystal} → {sensor} → {preamp} → {board}",
    cfProvNoBoard: "Kartsız (yalnız dedektör + ön yükselteç)",
    cfBtnBackBoard: "← Kartı Düzenle",
    cfResStaleMsg: "Akış girdileri değişti — gösterilen sonuç eskidi.",
    cfResStaleBoardMsg: "Kartta bir iz veya bileşen değişti — gösterilen sonuç eskidi.",
    cfResEmpty: "Henüz hesaplanmadı. Dedektör, ön yükselteç ve kart girdileriyle akışı çalıştırmak için ▶ Hesapla düğmesine tıklayın.",
    cfTblTimingTitle: "Zamanlama ve Darbe — Kartsız ve Kartlı Yan Yana",
    cfColMetric: "Ölçüt",
    cfColBare: "Kartsız",
    cfColBoard: "Kartlı",
    cfColDiff: "Fark (Kartlı − Kartsız)",
    cfColOrigin: "Kaynak / Motor",
    cfUncFootNote: "± değerleri yalnız MC sayım istatistiksel belirsizliğidir (5σ kırpılmış örnek σ'dan hesaplanan √2·2,3548·σ CTR üzerinde dağılımdan bağımsız jackknife 1σ); fark belirsizliği bağımsız karesel toplamdır (ortak tohumda üst sınır). Sistematik model sapması için yanındaki kör sınama uyarısına bakın.",
    cfRowCtrLe: "CTR — Sabit Eşik (Leading-Edge FWHM)",
    cfRowCtrCfd: "CTR — Sabit Oran (CFD FWHM)",
    cfRowThreshold: "Sabit Eşik Seviyesi",
    cfRowRiseTime: "%10–90 Yükselme Süresi",
    cfRowBoardDelay: "Kart Gecikmesi (%50 Kenar)",
    cfRowPeak: "Tek Hücre Tepe Genliği",
    cfRowCharge: "Tek Hücre Yükü",
    cfRowNoise: "Taban Gürültüsü (RMS)",
    cfNoiseBoardNotMeas: "kart etkisi: ÖLÇÜLMEDİ",
    cfNotMeasured: "ÖLÇÜLMEDİ",
    cfRingingWarn: "⚠ Çınlama kenarı dikleştiriyor: kartlı yükselme süresi ({board} ns) kartsızdan ({bare} ns) kısa. Bu bir zamanlama kazancı sayılmaz; zamanlama kartsız değerde bırakıldı, kartın etkisi ÖLÇÜLMEDİ.",
    cfPulsePlotTitle: "Tek Hücre Darbesi: Kartsız vs Kartlı",
    cfLgBare: "Kartsız",
    cfLgBoard: "Kartlı",
    cfBoardParTitle: "Kart Giriş Neti Parazitikleri",
    cfNoBoardSelected: "Kart dahil edilmedi; yalnızca dedektör + ön yükselteç hesaplandı.",
    cfParLength: "İz uzunluğu",
    cfParL: "Seri endüktans (L)",
    cfParC: "Net sığası (C_net)",
    cfParR: "Seri direnç (R)",
    cfParCSipm: "SiPM uç sığası (C_SiPM)",
    cfParDamping: "Sönüm oranı (ζ)",
    cfWarnTitle: "⚠ Kör Sınama Uyarısı",
    cfWarnFallback: "Kör sınama durumu zincir hesaplandığında sunucudaki güncel doğrulama kayıtlarından yüklenir; sonuç gelmeden önceki sınama durumu varsayılmaz.",
    cfNotesTitle: "Model Notları",
    cfErrInvalidFields: "Geçersiz veya eksik akış girdisi: {fields}",
    cfErrRequest: "Zincir hesaplama hatası",
  },
  en: {
    dropTitle: "Drop Any External File Here",
    dropSub: ".dfproj.json · .stl (CAD) · .lib/.cir (SPICE) · COMSOL .txt/.csv · .asc · .mph · .root · any file",
    lblProject: "Project",
    lblFidelity: "Fidelity",
    optAuto: "Auto (Adaptive)",
    optLod0: "LOD-0 (Fast Rust MC)",
    optLod1: "LOD-1 (Geant4 + SPICE)",
    optLod2: "LOD-2 (Geant4 Optical + SPICE)",
    optSpiceAuto: "Auto",
    optBehavioral: "Behavioral (LOD-0)",
    btnRun: "▶ Compute Study",
    btnRunning: "⏳ Computing...",
    btnImportAny: "+ Import File",
    btnExport: "Export .dfproj",
    btnExportLatex: "LaTeX (.tex)",
    btnExportBundle: "📦 Reproducible Bundle (.dfbundle.zip)",
    btnNewWizard: "✨ + New Experiment Wizard",
    btnSaveProject: "💾 Save / Save Project As",
    ttlRecent: "Recent projects",
    lblGallery: "Gallery",
    ttlGallery: "Ready-made examples (one click)",
    btnGalleryRun: "▶ Run example",
    galleryBlockedTag: "BLOCKED",
    galleryLoadErr: "Could not load the gallery",
    ttlUndo: "Undo (Ctrl+Z)",
    ttlRedo: "Redo (Ctrl+Y)",
    ttlDiag: "Report a problem: builds a local diagnostics ZIP (nothing is sent)",
    msgDiagOk: "Diagnostics bundle created: {file}\nNothing was sent; the file stays local.",
    msgDiagErr: "Could not create diagnostics bundle: ",
    btnOpenAddComp: "+ New Component (Catalog)",
    lblRunHistory: "Run History (A/B/C):",
    btnClearHistory: "Clear",
    wizardTitle: "New Experiment Wizard",
    lblWizTemplate: "Experiment Template",
    wizGamma: "Gamma Spectrometer (Cs-137 · 661.7 keV)",
    wizPet: "TOF-PET Coincidence (Na-22 · LYSO + SiPM)",
    wizMuon: "Cosmic Muon Hodoscope (EJ-200 + NNVT N2014 PMT)",
    wizSemi: "Semiconductor / X-Ray (Am-241 · 59.5 keV)",
    wizShield: "Shielding & High-Energy (Co-60 · 1173 / 1332 keV)",
    lblWizName: "Study Name",
    lblWizFile: "Filename (.dfproj.json)",
    lblWizEvents: "Event Count (N)",
    chkWizSaveDisk: "Save to disk (library/user_projects)",
    btnCreateWizard: "▶ Create & Compute",
    saveProjTitle: "Save / Save Project As",
    lblSaveProjName: "Project Title",
    lblSaveProjFile: "Filename (.dfproj.json)",
    saveProjHint: "Saved under library/user_projects/ and added to the top Project selector.",
    btnConfirmSaveProj: "💾 Save",
    addCompTitle: "Add Custom Catalog Component (.dfcomp)",
    lblCompPresets: "Quick Preset:",
    lblCompCat: "Category",
    optCatScint: "Scintillator (Crystal / Plastic)",
    lblCompPeakNm: "Peak Wavelength (nm)",
    lblCompVendor: "Vendor",
    lblCompPart: "Part Number",
    lblCompDesc: "Description / Datasheet Ref",
    chkCompAssignNow: "Assign to active project immediately",
    btnConfirmAddComp: "+ Save to Catalog",
    shieldCardTitle: "Shielding & Collimator Layers (Source → Detector)",
    btnAddShield: "+ Add Shield / Collimator",
    shieldEmptyHint: "No layers (unshielded direct beam). Add Pb, W, Cu, Al, Fe, HDPE, Water, or Concrete.",
    lblShieldMat: "Material",
    lblShieldThick: "Thick (mm)",
    lblShieldAper: "Aperture Ø (mm)",
    metricShieldTx: "Beer-Lambert Transmission",
    metricShieldBuildup: "Broad-Beam Build-Up (B)",
    metricShieldHvl: "HVL / TVL (Layer 1)",
    metricShieldStack: "Shield Stack & Areal Mass",
    metricShieldMfp: "Optical Depth (MFP)",
    deadTimePanelTitle: "High-Rate Throughput & Dead-Time Curve (True Rate n vs Observed Rate m)",
    lblDtModel: "Dead-Time",
    optDtNone: "None (Ideal)",
    optDtNonPar: "Non-Paralyzable",
    optDtPar: "Paralyzable",
    lblDtActMbq: "Activity (MBq)",
    lblDtDistMm: "Dist d (mm)",
    btnApplyDeadTime: "▶ Compute High-Rate",
    lgDtNonPar: "Non-Paralyzable m=n/(1+nτ)",
    lgDtPar: "Paralyzable m=n·e⁻ⁿᵗ",
    lgDtLoss: "Dead-Time Loss (%)",
    lgDtOp: "Operating Point",
    metricDtTrueObs: "True n → Observed m",
    metricDtLoss: "Dead-Time Loss",
    metricDtPileup: "Pulse Pile-Up (τ_p)",
    metricDtLimits: "Asymptote 1/τ & Peak 1/(eτ)",
    specToolkitTitle: "Spectroscopy Toolkit: Background Subtraction · Multi-Peak Calibration · ROI & Currie MDA",
    btnStoreBgRun: "📌 Store as Background",
    btnClearBgRun: "Clear Bg",
    lblCalibOrder: "Calibration",
    optCalibLin: "Linear (a₀+a₁V)",
    optCalibQuad: "Quadratic (a₀+a₁V+a₂V²)",
    btnAutoPickPeaks: "⚡ Auto-Pick Peaks",
    btnRunSpecAnalyze: "▶ Analyze ROI & MDA",
    lblIsoMixTitle: "Multi-Isotope Mixture (Weighted)",
    btnAddIsoMix: "+ Add Isotope",
    diagTitle: "🩺 Real-Time Physics Diagnostics",
    diagBadgeOk: "🩺 Physics Check: OK (6/6)",
    diagBadgeWarn: "🩺 Physics Check:",
    diagRecPrefix: "Recommendation:",
    btnCompareTable: "📊 Table",
    labScanTitle: "🧪 Lab Calibration Protocol (EC): HV Plateau & Threshold Scan",
    optLabHv: "HV Operating Plateau (HV_V, rate_hz)",
    optLabTh: "Integral Threshold Scan (V_th_mV, rate_hz)",
    btnDemoTh: "Demo Thresh",
    btnUploadCsv: "📂 Upload CSV",
    btnRunLabScan: "▶ Analyze (EC)",
    btnApplyLabHv: "✓ Apply HV to Project",
    labScanPlotTitle: "HV Plateau / Integral-Differential Scan (EC)",
    labScanCsvHint: "CSV: HV_V, rate_hz, err_hz or threshold_mV, rate_hz (EC lab data only)",   
    btnSolid3d: "Solid Shaded",
    btnWire3d: "Wireframe",
    lgExp: "Experimental",
    btnExpUpload: "+ Lab CSV",
    btnExpDemo: "Demo Lab",
    btnClear: "Clear",
    lblMcaMarkers: "Peak Markers",
    budgetTitle: "Energy Resolution Variance Budget (R² Quadrature)",
    paneModelBuilder: "Model Builder",
    paneStages: "Pipeline Stages (DAG Cache)",
    stagesHint: "Click <b>Compute Study</b> to execute pipeline.",
    tab3d: "3D Geometry & Tracks",
    tabSpice: "SPICE & Netlist",
    tabMca: "MCA Spectroscopy",
    tabField: "COMSOL & Ramo",
    tabSweep: "Parametric Sweep",
    tabCoinc: "Coincidence & TOF",
    tabChain: "SPICE Chain",
    tabSuite: "Engines · 3D MCA",
    tabCalib: "Calibration (EC)",
    tabHw: "Hardware Bridge",
    tabFem: "FEM Physics",
    tabOptics: "Optics (LOD-1.5)",
    ttlTabOptics: "Optical ray-tracing (LOD-1.5): crystal + wrap finish + SiPM; LCE, arrival histogram and finish comparison",
    ttlOpticsGrease: "Index-matched optical grease on the detector face",
    ttlOpticsDetector: "SiPM/PMT detector on the +Z face",
    opticsLblCrystal: "Crystal",
    opticsLblFinish: "Wrap Finish",
    opticsLblArray: "SiPM Array",
    opticsLblLut: "Angular LUT",
    opticsArrayTitle: "Multi-SiPM Light-Sharing &amp; Anger Map",
    opticsArrayHint: "Select a 2x2, 4x4, or 8x8 SiPM array to view light-sharing and Anger positioning.",
    opticsKpiAnger: "Anger (x, y) / DOI sigma_xy",
    opticsLblGrease: "Grease",
    opticsLblDetector: "Detector",
    opticsLblPhotons: "Photons",
    opticsLblPde: "PDE",
    btnRunOptics: "▶ Run Optics",
    btnCompareOptics: "Compare Finishes",
    opticsArrivalTitle: "First-Photon Arrival Histogram",
    opticsTracksTitle: "Ray-trace preview · first 200 photon paths from the engine",
    opticsTracksHint: "drag to rotate · green face: +Z detector",
    opticsLblSpin: "Spin",
    opticsDetFace: "+Z detector face",
    opticsPaths: "paths",
    opticsTrkDetected: "detected",
    opticsTrkAbsorbed: "absorbed",
    opticsTrkEscaped: "escaped",
    opticsTrkLost: "lost",
    opticsCompareTitle: "Wrap Finish Comparison",
    opticsAxisCounts: "counts",
    opticsThFinish: "Finish",
    opticsThLce: "LCE",
    opticsThEmitted: "Emitted",
    opticsThDetected: "Detected",
    opticsThAbsorbed: "Absorbed",
    opticsThEscaped: "Escaped",
    opticsThLost: "Lost",
    opticsThMeanNs: "Mean arrival [ns]",
    opticsCompareNote: "{n} photons per finish. ground: UNIFIED microfacet Fresnel; analytic_lut: analytic Fresnel/PTFE table (not measured DAVIS); select realsurface_davis for Geant4 RealSurface 2.2 DAVIS LUTs (LSO/LYSO).",
    opticsKpiEmitted: "Emitted photons",
    opticsKpiDetected: "Detected",
    opticsKpiLce: "Light Collection Efficiency (LCE)",
    opticsKpiMeanArrival: "Mean Arrival",
    opticsMsgRunning: "Computing…",
    opticsMsgDone: "Optics study done",
    opticsEmpty: "Press ▶ Run Optics for an optical study.",
    lblOptics: "Optics",
    tabOptuq: "Optimization & UQ",
    ttlTabOptuq: "Design optimization (Bayesian, Pareto) and uncertainty quantification (Sobol, MC-UQ)",
    ttlOptuqRho: "UQ mode input correlation rho in [0, 1) (0 = independent; > 0 = Gaussian copula)",
    optuqLblMode: "Mode",
    optuqModeBayes: "Bayesian Optimization",
    optuqModeUq: "MC UQ (Sobol · Saltelli/Jansen)",
    optuqModePareto: "Pareto Front",
    optuqLblBench: "Benchmark",
    optuqLblSeed: "Seed",
    optuqLblNInit: "n_init",
    optuqLblNIter: "n_iter",
    optuqLblNSamples: "n_samples",
    optuqLblSampling: "Sampling",
    optuqLblAcq: "Acquisition",
    optuqLblRho: "rho",
    btnRunOptuq: "▶ Run",
    optuqConvTitle: "Convergence Curve / f Distribution",
    optuqDistTitle: "Candidates / Input–Output",
    optuqMsgRunning: "Computing…",
    optuqMsgDone: "Optimization / UQ study complete",
    optuqEmpty: "Press ▶ Run for a study (Bayes / MC UQ / Pareto).",
    lblOptuq: "Optimization & UQ",
    optuqKpiBest: "Best f",
    optuqKpiEvals: "Evaluations",
    optuqKpiLml: "GP LML",
    optuqKpiMean: "Mean μ",
    optuqKpiStd: "Std σ",
    optuqKpiSobol: "Sobol S₁ / S_T (Saltelli/Jansen)",
    optuqKpiCi95: "95% CI",
    optuqKpiFront: "Pareto points",
    optuqKpiDom: "Dominated",
    optuqKpiCands: "Candidates",
    optuqAxisEval: "evaluation #",
    optuqAxisValue: "f(x)",
    optuqAxisX1: "x₁",
    optuqAxisX2: "x₂",
    optuqAxisCount: "count",
    optuqLgBest: "Best-so-far",
    optuqLgFront: "Pareto front",
    optuqLgAll: "All points",
    tabAnalysis: "Analysis",
    btnCancel: "■ Cancel",
    btnCancelling: "⏳ Cancelling...",
    jobCancelled: "Study cancelled",
    shapeHex: "Hexagonal prism (across flats, length)",
    lblCalibMode: "Model",
    btnCalibPreset: "Load Real EC Data",
    btnCalibUpload: "Upload CSV / NPESv2",
    btnRunCalibFit: "▶ Calibrate (Fit)",
    btnRunHoldout: "Verify Holdout",
    calibFitTitle: "Measured vs Calibrated Model (Heckbert Axes)",
    calibResidTitle: "Residuals (y_meas − y_model)",
    calibDataInputTitle: "Measured Points (x, y — CSV or NPESv2)",
    calibCatalogTitle: "Open-Dataset Registry (DATASETS.md)",
    btnApplyCalib: "✓ Apply to Project & Before/After",
    evBenchTitle: "External MC Cross-Check (EV — 13 Geant4 TOF-PET Studies)",
    evPolicyBadge: "EV · Excluded from Calibration Fits",
    btnSweep1d: "1D Sweep",
    btnSweep2d: "2D Heatmap & Pareto",
    lblFastLod0: "Fast LOD-0",
    btnRunSweep2d: "▶ 2D Sweep & Pareto",
    sweepHeatmapTitle: "2D Parameter Heatmap (★ = Pareto Optimal)",
    sweepParetoTitle: "Pareto Trade-Off Frontier (FWHM ↓ vs Efficiency/SNR ↑)",
    lgLow: "Low",
    lgHigh: "High",
    lgParetoFront: "Pareto Front",
    lgOtherGrid: "Dominated Grid",
    lblThick: "Thickness (mm)",
    lblPlanes: "Planes",
    optPlanes2: "2-Fold Pair",
    optPlanes3: "3-Fold Telescope",
    lblActivityKbq: "Activity (kBq)",
    coincGeoTitle: "Multi-Detector Geometry · Solid Angle Ω & Coincidence Rates (R_true vs R_acc = 2τR₁R₂)",
    lgDetectors: "Detectors",
    lgSolidAngle: "Solid Angle Ω / LOR",
    lgSourceRays: "Source / Muon Tracks",
    lgMeas: "Measured",
    lgModelFit: "Model Fit",
    lgResid: "Residual",
    lblHwSource: "Source",
    optHwAuto: "Auto (Oscilloscope / PMT1-PMT2 / STM32)",
    optHwPmtPair: "PMT1-PMT2 Oscilloscope CSV",
    optHwScope: "Single-Ch Oscilloscope CSV",
    optHwStm32: "STM32 Timestamped Event CSV",
    lblPolarity: "Polarity",
    optPolPos: "Positive (+)",
    optPolNeg: "Negative (−)",
    lblCompareAgainst: "Compare Against",
    optCmpMca: "Active MCA Spectrum",
    optCmpTof: "Active TOF Δt Histogram",
    btnUploadHwCsv: "+ Upload Hardware CSV",
    btnRunHwBridge: "▶ Threshold-Coinc & χ²/dof",
    hwCompareTitle: "Hardware Counts vs Simulation (Live Scaled Overlay)",
    lgHwCsv: "Hardware CSV",
    lgSim: "Simulation",
    hwResidTitle: "Live Pull Residuals (O − E) / √σ² & χ²/dof",
    lgPullResid: "Pull Residual (σ)",
    hwWaveTitle: "Oscilloscope / PMT1-PMT2 Waveform Preview (V_th threshold)",
    hwLiveTitle: "📡 Live STM32 / Serial DAQ Stream (Web Serial + Simulator)",
    btnLiveSerial: "🔌 Connect Serial",
    btnLiveSim: "▶ Live STM32 Simulator",
    btnLiveClear: "Clear",
    btnLiveToHv: "→ Send to EC HV Plateau",
    hwLivePlotTitle: "Live Count Rate & Coincidence Stream (Ch1 / Ch2 / Coinc [Hz])",
    hwRawCsvTitle: "Raw Hardware CSV (Oscilloscope `t_ns, V1, V2` or STM32 `event_id, t1_ns, v1_mv, t2_ns, v2_mv`)",
    btnAbout: "About",
    btnPanels: "◀ Panels",
    btnEnginesMenu: "⚙ Engines ▾",
    btnFileMenu: "📁 File ▾",
    popEnginesTitle: "Solvers & Engine Status",
    popFileTitle: "Import & Export",
    lblVersion: "Version:",
    lblBuild: "Build:",
    lblWhatsNew: "What's new:",
    lblLoading: "loading…",
    lblAuthor: "Author:",
    lblLicense: "License:",
    lblCitation: "Citation (CITATION.cff):",
    aboutSubtitle: "Multiphysics Radiation & Particle Detector Workbench",
    lblRepo: "Repository",
    btnCopyCitation: "Copy",
    lblShowWatermark: "Show watermark on screen plots (always omitted from PNG/LaTeX exports)",
    btnShutdown: "⏻ Stop",
    semiMcaBadge: "COMSOL 3D + Hecht MCA:",
    btnRunSemiMca: "▶ Run 3D Semi MCA",
    semiCceTitle: "Depth z (µm) → CCE(z) [%]: Analytical Hecht vs Numerical Ramo",
    semiMcaTitle: "Semiconductor MCA Spectrum (Fano + ENC + Hole Tailing)",
    rootPanelTitle: "CERN ROOT 6.36 Native Inspector (TTree + TH1D::Fit)",
    btnRunRoot: "▶ Inspect ROOT",
    comsolBatchTitle: "COMSOL Multiphysics 6.1 Live Batch Solver (.mph)",
    btnRunComsol: "▶ Solve .mph",
    lblSensorStage: "Sensor",
    btnSyncG4: "G4 → Chain",
    btnRunChain: "▶ Run Chain",
    chainWaveTitle: "Analog TIA (V_amp1/2) → TLV3601 (V_comp1/2) → SN74LVC1G08 (V_coinc)",
    chainWalkTitle: "Hardware Time-Walk (ps) & Electronic Jitter σ_t (ps)",
    sumChainDeck: "Generated Multi-Stage Vendor SPICE Netlist (.cir)",
    hint3d: "Drag to orbit · Scroll to zoom (Box / Cylinder / Custom .stl CAD Mesh)",
    lgOther: "other",
    btnResetView: "Reset View",
    sumSpiceDeck: "Generated SPICE Netlist (.cir)",
    mcaSubtitle: "Pulse-height MCA histogram & Gaussian photopeak fit",
    lgMca: "MCA Counts",
    lgGauss: "Gaussian Fit",
    lblComsolField: "COMSOL Field",
    lblMaterial: "Material",
    lblDepth: "Depth z (µm)",
    optFieldSpiceAuto: "Auto (LTspice/ngspice)",
    optRamoOnly: "Ramo Only",
    btnRunField: "▶ Run Field + Ramo",
    btnSolving: "⏳ Solving...",
    btnUploadComsol: "Upload COMSOL .txt",
    ramoCurrentTitle: "Shockley–Ramo Induced Current i(t) [µA]",
    sumFieldDeck: "Shockley–Ramo → SPICE PWL Netlist (.cir)",
    lblParam: "Parameter",
    lblValues: "Values (comma-separated)",
    btnRunSweep: "▶ Run Parametric Sweep",
    btnSweeping: "⏳ Sweeping...",
    sweepMetaHint: "Reuses upstream SHA-256 cache across points",
    thValue: "Value",
    thEff: "Eff (%)",
    thPeak: "Photopeak (mV)",
    thClip: "Clipped",
    thCache: "Cache Hits",
    thTime: "Time (ms)",
    lblSetup: "Setup",
    optMuon: "Cosmic Muon Hodoscope (EJ-200 + PMT)",
    optPet: "511 keV Back-to-Back PET (LYSO + SiPM)",
    optTomo: "Cosmic Muon Scattering Tomography (4-Plane + PoCA)",
    lblTomoMat: "Target",
    lblTomoThick: "Target X (mm)",
    lblTomoMom: "p_μ (MeV/c)",
    lblTomoTrkSep: "Tracker Δz (mm)",
    lblStretchNs: "Stretcher τ (ns)",
    lblMcuUs: "STM32 τ_MCU (µs)",
    tomo2dTitle: "2D Scattering Angle Histogram (Δθ_x, Δθ_y) [mrad]",
    tomoRmsZTitle: "PDG Highland θ_RMS vs Atomic Number Z",
    tomoPocaTitle: "3D PoCA Z-Profile (Scattering Power Σθ² vs Z [mm])", 
    lblTomoObjMat: "Embedded Object",
    optTomoObjNone: "None (Uniform Slab)",
    lblTomoObjSize: "Size (mm)",
    btnTomoDemoEmbed: "Demo Pb@Concrete",
    voxelPocaTitle: "🧊 3D Voxel PoCA Scattering Density Slices — λ(x,y,z) [mrad²/cm]",
    sliceXyTitle: "XY Horizontal Slice (fixed Z)",
    sliceXzTitle: "XZ Vertical Slice (fixed Y)",
    sliceYzTitle: "YZ Vertical Slice (fixed X)", 
    lblSep: "Sep (mm)",
    lblOffset: "Offset z (mm)",
    lblGate: "Gate ±(ns)",
    lblDisc: "Disc",
    optCfd: "CFD (Walk-Free)",
    optLe: "Leading-Edge",
    lblEvents: "Events",
    btnRunCoinc: "▶ Run Coincidence",
    tofTitle: "Time-of-Flight Δt = t₂ − t₁ Histogram & Gaussian CTR Fit",
    lgCoinc: "Coinc Counts",
    scatterTitle: "Ch1 vs Ch2 Pulse Amplitude Correlation (True vs Accidental)",
    lgTrueCoinc: "True Coinc",
    lgAccCoinc: "Accidental",
    grpGlobal: "Global Definitions",
    grpComp: "Component 1 (Detector)",
    grpSemi: "Semiconductor & Fields",
    grpStudy: "Study, Catalog & Files",
    nodeParams: "Parameters",
    nodeGeo: "Geometry (CAD/Primitive)",
    nodeScint: "Scintillator & Material",
    nodeSource: "Radiation Source",
    nodeSensor: "Photodetector (SiPM/PMT)",
    nodeElec: "Electronics (SPICE)",
    nodeField: "COMSOL Field & Ramo",
    nodeStudy: "Study & MCA Settings",
    nodeCatalog: "Vendor Library (.dfcomp)",
    nodeFiles: "External Files (Any)",
    paneFeatureTree: "Feature Tree",
    btnFeatureTree: "🌳 Feature Tree",
    ftPrimitive: "Primitive",
    ftExtrude: "Extrude",
    ftRevolve: "Revolve",
    ftChamfer: "Chamfer",
    ftBoolean: "Boolean",
    ftPattern: "Pattern",
    ftTransform: "Transform",
    ftNoData: "No parametric CAD feature tree loaded.",
    ftSourceLabel: "CAD Tree",
    ftProjectOnly: "— Active Project Geometry (.dfproj) —",
    ftRebuild: "▶ Rebuild",
    ftRebuilding: "⏳ Rebuilding…",
    ftLoadExample: "Load Example CAD Tree",
    ftBackProject: "Project View",
    ftStepsTitle: "Feature Steps",
    ftParamsTitle: "Parameters",
    ftProjectNodesTitle: "Project Geometry Nodes",
    ftShieldNodesTitle: "Shielding Layers",
    ftSuppress: "Suppress",
    ftUnsuppress: "Enable",
    ftSuppressedTag: "SUPPRESSED",
    ftOutputTag: "OUTPUT",
    ftWatertightOk: "Watertight ✓",
    ftWatertightBad: "Non-watertight ⚠",
    ftEmptyStep: "Empty solid",
    ftTris: "Tris",
    ftVerts: "Verts",
    ftVol: "Vol",
    ftArea: "Area",
    ftLoadErr: "Feature tree error",
    ftStepHint: "Click a step to preview its intermediate mesh in 3D; checkbox suppresses it.",
    ttlRendererBadge: "Active 3D rendering backend (WebGL1 or 2D fallback)",
    ttlFeatureTreeToggle: "Toggle the parametric feature tree panel",
    titleParams: "Settings — Global Parameters",
    cardParams: "Parametric Expressions (COMSOL-style)",
    tipParams: "Tip: Switch the top <b>Project</b> dropdown to <code>hex_stl_lyso_sipm.dfproj.json</code> or drag &amp; drop <b>any external file</b> (.stl, .lib, .cir, COMSOL .txt, .dfproj.json) anywhere onto this window.",
    titleGeo: "Settings — 3D Geometry (Primitive & CAD .stl)",
    titleField: "Settings — COMSOL 6.x Field & Shockley–Ramo",
    titleScint: "Settings — Scintillator Material",
    titleSource: "Settings — Primary Radiation Source",
    titleSensor: "Settings — Photodetector (Vendor Library)",
    titleElec: "Settings — SPICE Readout Electronics",
    titleStudy: "Settings — Study & MCA",
    titleCatalog: "Vendor Component Catalog (.dfcomp)",
    titleFiles: "External Workspace Files",
    filesDesc: "Upload any external file via <b>📁 File ▾ → + Import File</b> or drag-and-drop. Recognized detector files (.dfproj.json, .stl, .lib/.cir, COMSOL .txt) bind automatically; all other files are stored with SHA-256 digests and can be previewed here.",
    btnPickAny: "Choose File from Disk...",
    btnPreview: "Preview",
    btnLoad: "Load",
    noFiles: "No external files uploaded yet.",
    g4Lod0Bar: "LOD-0 analytic MC active (switch Fidelity to Auto / LOD-1 / LOD-2 for real Geant4 3D tracks & CERN .root).",
    spiceLod0Deck: "Switch Fidelity to LOD-1 / LOD-2 to execute LTspice or ngspice and view the generated .cir netlist.",
    fieldDeckHint: "Run Field + Ramo with SPICE enabled to view the generated PWL deck.",
    readyMsg: "Ready · DetForge Studio Local Multiphysics Orchestrator",
    runningMsg: "Executing multiphysics pipeline (Geant4 + SPICE)...",
    metricPeak: "Photopeak Centroid",
    metricRes: "Energy Resolution (R)",
    metricEff: "Interaction & PDE/QE",
    metricCharge: "Mean Charge & Noise",
    metricDrift: "Carrier Drift Times",
    metricRamo: "Shockley–Ramo Integral",
    metricGrid: "COMSOL Grid & Pairs",
    metricSpicePeak: "SPICE TIA Peak",
    metricTofMean: "TOF Centroid Δt",
    metricCtr: "Timing FWHM (CTR)",
    metricTrueAcc: "True / Accidental",
    metricRandRate: "Random Rate (2τR₁R₂)",
    // FEM / Analysis tabs and untranslated labels (i18n sweep)
    ttlPanels: "Hide / show side panels",
    hwProbing: "Probing engines...",
    ttlAnyFile: "Any file (.dfproj.json, .stl, .lib, .cir, COMSOL .txt, .csv, .asc, ...)",
    ttlShutdown: "Stop the server cleanly",
    inspectorDefault: "Settings — Parameters",
    ttlTabFem: "FEM heat / structural / electrostatics (project physics block)",
    ttlTabAnalysis: "Python / ROOT analysis of archived runs",
    runMetaReady: "Ready",
    lgElectron: "e⁻ (electron)",
    phCalibPeaks: "mV:keV, mV:keV (e.g. 310:661.7, 620:1332.5)",
    phAuto: "auto",
    ttlFastLod0: "Fast LOD-0 analytic MC + behavioral TIA",
    optConcrete: "Concrete (Z=11.1)",
    optAirEmpty: "Air (empty)",
    ttlCenterX: "Center X (mm)",
    ttlCenterY: "Center Y (mm)",
    ttlCenterZ: "Center Z (mm)",
    optDirectPwl: "Direct PWL (15 pF)",
    lblEngine: "Engine",
    optAutoLtspice: "Auto (LTspice)",
    optBehavioralShort: "Behavioral",
    ttlSyncG4: "Use the active Geant4/MCA mean charge as Q1/Q2",
    optCztLow: "CZT (300 K · low μτ_h)",
    optCdteLow: "CdTe (300 K · low μτ_h)",
    ttlOverride: "Run even if field and material do not match",
    lblOverride: "Override",
    lgCceNum: "Numerical CCE(z)",
    lgHecht: "Analytic Hecht",
    lgEShare: "e⁻ share",
    lgHShare: "h⁺ share",
    phRootPath: "Empty = latest Geant4 step2_hits.root",
    rootSummaryInit: "Inspect the Geant4 step2_hits.root file with the local WSL2 CERN ROOT.",
    phComsolStudy: "std1 (opt.)",
    comsolLogInit: "COMSOL 6.1 comsolbatch.exe ready. Enter a .mph file path and run.",
    optCalSat: "SiPM Saturation (#1 Hamburg)",
    optCalWalk: "Leading-Edge Walk (#4 LYSO CTR)",
    optCalHv: "PMT HV Gain (#5 NNVT N2014)",
    optCalDcrThr: "PMT DCR Threshold (#5 NNVT N2014 · 800 V)",
    optCalPeak: "Gamma Photopeak (#6/#7/#8)",
    loadingDots: "Loading...",
    thStudyG4: "Study (Geant4 v2_Detailed)",
    thReadoutSurface: "Readout / Surface",
    anLblRun: "Run",
    ttlReloadRuns: "Reload the run archive",
    anLblTemplate: "Template",
    ttlWallClock: "Wall-clock limit",
    anLblTimeout: "Timeout (s)",
    ttlMemLimit: "Memory limit of the script process (RLIMIT_DATA)",
    anLblMem: "Memory (MB)",
    anRunBtn: "▶ Run analysis",
    ttlSaveCopy: "Save the editor contents as your own copy (analysis/user/)",
    anSaveCopy: "Save copy…",
    ttlDeleteCopy: "Delete this user copy",
    anDeleteCopy: "Delete copy",
    ttlRunZip: "All data of the selected run as a zip",
    anRunData: "⬇ Run data",
    ttlRunReport: "Report of the selected run (Markdown): seed, versions, project SHA-256, summary",
    anRunReport: "⬇ Report",
    ttlRunPlot: "Plot of the selected run (PNG)",
    anRunPlot: "⬇ Plot",
    ttlResultZip: "Script, outputs, plots and report of the shown analysis",
    anResultData: "⬇ Analysis result",
    anLoadingTemplates: "Loading templates…",
    anModified: "● modified",
    anNoAnalysis: "No analysis yet.",
    anSubPlots: "Plots",
    anSubTables: "Tables",
    anSubConsole: "Console",
    anSubReport: "Report",
    anSubHistory: "History",
    anPlotsHint: "Plots saved with <code>detforge.save_figure</code> / <code>detforge::save_canvas</code> appear here.",
    anTablesHint: "Tables saved with <code>save_table</code> appear here.",
    thMeanPe: "Mean PE",
    errProjectLoad: "Project load error",
    btnRunFem: "▶ Run FEM only",
    btnFemToField: "→ Send Field to Ramo / 3D MCA",
    btnFemCompareCzt: "⚖ Planar vs Pixelated CZT (Small-Pixel MCA)",
    lblFemCztIrrad: "Irradiation:",
    optFemCztCathode: "Cathode (default)",
    optFemCztAnode: "Anode",
    optFemCztSide: "Side",
    femCztTitle: "Small-Pixel Effect: Planar vs 2×2 mm Pixelated CZT (662 keV, 3D FEM + XCOM/Compton/Ramo MCA)",
    femCztLgPlanar: "Planar CZT (hole tailing)",
    femCztLgPixel: "Pixelated CZT (2×2 mm)",
    femCztMcaTitle: "662 keV Photopeak Spectrum Overlay (3D MCA)",
    femCztCceTitle: "Depth-Dependent CCE(z) & Weighting Potential Φw(z)",
    femCztMPhiw: "Φw(L/2) Pixel vs Planar",
    femCztMCce: "Mean CCE (%)",
    femCztMTail: "Hole-Tail Fraction (%)",
    femCztMFwhm: "Photopeak FWHM (keV)",
    femCztPixelGain: "pixelated gain",
    femCztHoleTail: "tail shift",
    femCztRunning: "Solving 3D FEM (Planar + Pixelated CZT) and 662 keV Hecht/Ramo MCA…",
    femCztDone: "Small-Pixel comparison ready: CCE {ccePx}% vs {ccePl}% (Φw={phiPx})",
    femNoElectrostatics: "This project has no electrostatics FEM block (open fem_czt_pixelated or fem_cdte_detector).",
    femExportingField: "Exporting 3D FEM drift and weighting potential…",
    femExportedField: "Exported 3D FEM field: {path} (mid-depth Φw = {phiw})",
    femHeat: "Heat",
    femStructural: "Structural",
    femElectrostatics: "Electrostatics",
    femAlong: "along {axis}",
    femSensor: "sensor",
    femTransient: "transient",
    femSteady: "steady",
    femTets: "tets",
    femThermalStrain: "thermal strain",
    femPcgIt: "PCG it.",
    femEmptyNoProject: "No project is open.",
    femEmptyNotRun: "The project has a FEM (<code>physics</code>) block but it has not been solved yet: compute the study or press \"Run FEM only\".",
    femEmptyNoBlock: "This tab is empty because the selected project (<b>{name}</b>) has no FEM <code>physics</code> block. Heat, structural and electrostatic solutions are only produced when that block is defined.",
    femEmptyHelp: "Open a ready FEM example or attach a starter block to this project (FR4 board + SiPM die + ASIC heat source; mesh, materials and boundary conditions can be edited afterwards in the Settings panel).",
    femOpenExample: "Open example: {name}",
    femAddBlock: "+ Add a FEM block to the project",
    femExampleMissing: "Example not in the project list: {path}",
    femBlockAdded: "FEM block added (fem_sipm_heating template). Solve it with \"Run FEM only\"; save the project to keep it.",
    femNoBlock: "The project has no physics block (see examples/fem_*.dfproj.json).",
    femSubmitting: "Submitting FEM job…",
    femSubmitFailed: "FEM submit failed (HTTP {status})",
    femPollFailed: "Job poll failed (HTTP {status})",
    femJobDone: "FEM job {id} done.",
    femJobFailed: "FEM job failed",
    femJobCancelled: "FEM job cancelled.",
    femJob: "FEM job",
    femError: "FEM error",
    anConfirmDiscard: "Discard the unsaved changes in the editor?",
    anRunsUnavailable: "Run archive unavailable",
    anNoRuns: "— no archived runs: compute a study or sweep first —",
    anTemplatesUnavailable: "Templates unavailable",
    anGroupBuiltin: "Built-in templates (read-only)",
    anGroupUser: "My copies (analysis/user)",
    anEmptyScriptOpt: "— empty script —",
    anTemplateLoadFailed: "Cannot load the template",
    anDefinesVoid: "defines void analysis()",
    anYourCopy: "your copy",
    anYourCopyOf: "your copy of {src}",
    anKindMismatch: "This template expects a {want} run; the selected run is a {got} run.",
    anSettings: "Settings (variables at the top of the script)",
    anEmptyScriptInfo: "Empty script: write your own analysis. <code>detforge</code> (Python) and <code>detforge.h</code> (ROOT) load the selected run.",
    anEnvReady: "Analysis environment ready: Python {py} · ROOT: {root}",
    anRootMissing: "not found (only C++ templates are affected)",
    anEnvChecking: "Checking the analysis environment (WSL)…",
    anEnvNotConfigured: "Analysis environment not configured: env_profile.json names no dedicated Python interpreter.",
    anEnvNoPython: "The WSL Python interpreter did not start (<code>{py}</code>). {detail}",
    anEnvMissingModules: "WSL Python runs but these modules are missing: <b>{mods}</b>. The Python templates fail because of this.",
    anEnvSetupHelp: "Setup (once, in PowerShell at the repo root; installs Miniforge + the conda env <code>detforge</code>, needs internet):",
    anCopy: "Copy",
    anCopied: "✓ Copied",
    anEnvRecheck: "Check again",
    anBuiltinPeak: "Built-in photopeak fit (Rust)",
    anBuiltinHelp: "Works without the environment: Gaussian + linear background fit of the per-event pulse heights of the selected run (same model as the photopeak_fwhm template).",
    anSelectRunFirst: "Select an archived run first.",
    anPkMean: "Mean",
    anPkResolution: "Resolution (FWHM/mean)",
    anPkEngine: "Engine's own fit",
    anPkWindow: "Fit window",
    anPkEvents: "Events in window",
    anBuiltinModel: "Model: A·exp(−(x−μ)²/2σ²) + b₀ + b₁(x−μ), Poisson weights, window μ ± 2.5σ, 4 bins per σ, 3 passes.",
    anBuiltinDone: "Built-in photopeak fit done ({run}).",
    anPromptCopyName: "Name of your copy (lowercase letters, digits and _; saved in analysis/user/):",
    anConfirmOverwrite: "Overwrite your copy '{name}'?",
    anSavedAs: "Saved as",
    anSaveFailed: "Save failed",
    anConfirmDelete: "Delete your copy '{id}' (analysis/user/{id}/)? This cannot be undone.",
    anDeleted: "Deleted {id}.",
    anDeleteFailed: "Delete failed",
    anCancelBtn: "■ Cancel",
    anCancelling: "⏳ Cancelling...",
    anCannotStart: "Cannot start",
    anFailedToRun: "Analysis failed to run",
    anCancelled: "Analysis {id} cancelled.",
    anQueued: "Queued",
    anRunning: "Running",
    anLostTrack: "Lost track of the analysis",
    anCancelFailed: "Cancel failed",
    anEmpty: "empty",
    anFirstRows: "First {n} rows shown — download the CSV for all.",
    anCannotLoad: "Cannot load analysis {id}",
    anOutputFiles: "{n} output file(s)",
    anInputModified: "input run changed during the script!",
    anNoPlots: "No plots.",
    anNoTables: "No tables.",
    anNoReport: "(the script wrote no report.md — use detforge.report(...))",
    anNoHistory: "No analyses on this run yet.",
    anEditorFailed: "Code editor failed to load (ui/vendor/codemirror).",
    anNoApi: "This server has no analysis API — use df-server.",
    errOf: "{what} error",
    lblVCD: "VCD",
    lblSweep: "Sweep",
    lblSpectroscopy: "Spectroscopy",
    lblSave: "Save",
    lblValidation: "Validation",
    tabHistory: "History",
    tabBench: "Validation",
    benchTitle: "Validation dashboard",
    benchNote: "Validation against published open detector data is in progress; benchmark datasets are not included in the public release (see scripts/fetch_and_calibrate.py).",
    benchStPass: "PASSED",
    benchStFail: "FAILED",
    benchStBlocked: "BLOCKED",
    benchStNotEval: "NOT MEASURED",
    benchStUnknown: "?",
    benchColId: "ID",
    benchColBench: "Benchmark",
    benchColResult: "Result",
    benchColReason: "Reason / numbers",
    benchColDate: "Date",
    benchColSource: "Source",
    benchNoDoi: "No DOI",
    benchNoDate: "not stated",
    histTitle: "Last 20 runs",
    histRefresh: "Refresh",
    histCompare: "Compare",
    histHint: "Select two runs and press Compare.",
    histPick2: "Select exactly two runs.",
    histNone: "No runs in the archive.",
    histLoadFail: "Could not load history",
    histJobs: "Active jobs",
    histColRun: "Run",
    histColKind: "Kind",
    histColProject: "Project",
    histColTime: "Time",
    histMetric: "Metric",
    histDelta: "Delta",
    histOnlyDiff: "Only differences",
    histNoMetrics: "No numeric fields to compare.",
    lblSPICEChain: "SPICE chain",
    lblNPESImport: "NPES import",
    lblLabScan: "Lab scan",
    lblLaTeX: "LaTeX",
    lblHoldout: "Holdout",
    lblHardwareBridge: "Hardware bridge",
    lblFilePreview: "File preview",
    lblField: "Field",
    lblExpOverlay: "Exp overlay",
    lblDatasetCatalog: "Dataset catalog",
    lblCoincidence: "Coincidence",
    lblCatalog: "Catalog",
    lblCancel: "Cancel",
    lblCalibration: "Calibration",
    lblCOMSOLBatch: "COMSOL Batch",
    lblCERNROOT: "CERN ROOT",
    lblBundle: "Bundle",
    lbl2DSweep: "2D Sweep",
    lbl3DSemiMCA: "3D Semi MCA",
    lblEVLoad: "EV load",
    lblUpload: "Upload",
    msgSelectLib: "Select a .lib/.cir file and enter an ID.",
    msgServerStopped: "✓ DetForge Studio server stopped cleanly. You can close this tab.",
    msgRunG4First: "Run a Geant4/MCA study first to sync charge.",
    msgRunBeforeLatex: "Run a study first before exporting LaTeX.",
    msgRunCoincFirst: "Run Coincidence & TOF first.",
    msgEnterMph: "Enter a COMSOL .mph file path first.",
    msgBaseNotLoaded: "Base project not loaded.",
    msgNoRunsExport: "No runs to export.",
    msgFileNameRequired: "A file name is required.",
    errWord: "Error",
    msgInvalidProject: "Invalid project ({n})",
    msgInitFailed: "Init failed",
    msgWizardSaveWarn: "Wizard save warning",
    msgComsolRunning: "Running COMSOL 6.1 comsolbatch.exe on {mph}...",
    msgComsolDone: "COMSOL 6.1 batch completed in {s} s.",
    msgLoaded: "Loaded {name}",
    msgExportedCsv: "Exported {n} runs to detforge_run_comparison.csv",
    msgExportedTex: "Exported & copied LaTeX table ({n} runs) to detforge_run_comparison.tex",
    msgExportedLatex: "Exported LaTeX report ({file})",
    msgPlateauApplied: "EC Plateau V_op = {v} V applied to active project.",
    msgSyncedCharge: "Synced Geant4/MCA mean charge ({q} pC) into Multi-Stage SPICE Chain.",
    msgSweepDone: "Sweep {p} ({n} pts) · {ms} ms.",
    msgSweep2dDone: "2D Sweep {x} × {y}: {n} Pareto ({ms} ms).",
    msgEvents: "{n} events.",
    msgImportedSpectrum: "Imported {v} spectrum ({n} bins, {det})",
    msgExportedVcd: "Exported IEEE 1364 VCD ({file}, {n} events for GTKWave/STM32).",
    lblCurves: "Curves",
    lblKey: "key",
    holdoutNeedFit: "Run the calibration fit first.",
    holdoutStaleFit: "Mode changed: re-run the fit for this mode before the holdout check.",
    holdoutUsesSet: "Checks the fit parameters against the library holdout set '{set}' (enter independent points never used in the fit).",
    holdoutNoSet: "The library has no holdout set for the '{mode}' model; a holdout check is not possible for it.",
    holdoutSamePoints: "The points are the ones used in the fit: that is not a holdout check. Enter independent measurement points not used in the fit.",
    phRoiAuto: "auto",
    ttlRoiAuto: "Empty = automatic ROI on the photopeak (centroid ± 1.25 FWHM)",
    roiAutoTag: "auto: photopeak",
    tabAssistant: "Assistant",
    ttlTabAssistant: "Local documentation assistant & guided start (127.0.0.1 only)",
    asstPrivacy: "🔒 100% local (127.0.0.1): Knowledge index (BM25) and optional Ollama run locally; zero data leaves your PC.",
    asstChatTitle: "Local Documentation Assistant (BM25 + Ollama)",
    asstReady: "Ready (local search + optional Ollama).",
    asstLblModel: "Model",
    asstLblUrl: "Local Server",
    asstQueryPh: "e.g., What is the SiPM saturation or bias_mismatch threshold?",
    btnAsstAsk: "💬 Ask & Cite Sources",
    asstAnswerInit: "Grounded documentation answer appears here. Unmatched queries return \"Not in the documentation\".",
    asstSourcesTitle: "Source Documents (BM25):",
    asstGuideTitle: "Guided Start Wizard (Rule-Based)",
    asstGuideDesc: "Works without Ollama; recommendations apply only when you click Apply.",
    asstLblMeas: "Measurement Goal",
    asstMeasGamma: "Gamma Spectroscopy (511 / 662 keV)",
    asstMeasPet: "TOF-PET Coincidence",
    asstMeasMuon: "Cosmic Muon Coincidence",
    asstMeasOther: "General 3D / Sweep",
    asstLblCrystal: "Crystal / Scintillator",
    asstLblSensor: "Sensor",
    asstLblElec: "Electronics",
    asstAny: "Any",
    asstElecTia: "Fast TIA / SPICE",
    asstElecCoinc: "Coincidence & TOF",
    asstElecBehav: "Behavioral (LOD-0)",
    btnAsstGuide: "🧭 Get Recommendation",
    btnAsstApply: "▶ Apply",
    asstGuideInit: "Select measurement, crystal, sensor, and electronics, then click Get Recommendation.",
    asstAsking: "Searching local docs...",
    asstGuiding: "Computing recommendation...",
    asstStatusLlm: "Answered by local Ollama (BM25-grounded).",
    asstStatusFallback: "Rule-based excerpts (Ollama offline/unreachable).",
    asstStatusNotInDocs: "Not in the documentation (hallucination blocked).",
    asstNoSources: "No matching documentation sources.",
    asstApplied: "Applied assistant recommendation: {id} ({tab})",
    tabDaq: "DAQ / DSP",
    ttlTabDaq: "DAQ / DSP: analog TIA/SPICE → ADC → FPGA filter → TDC + M-of-N",
    daqLblSource: "Source",
    daqSrcSynthetic: "TIA/Muon Pulse Train",
    daqSrcStudy: "Active Study TIA/SPICE",
    daqLblFs: "ADC f_s (MSPS)",
    daqLblBits: "Bits (N)",
    daqLblFsr: "FSR (V)",
    daqLblNoise: "Noise (mV)",
    daqLblJitter: "Jitter (ps)",
    daqLblFilter: "FPGA Filter",
    daqFiltTrap: "Trapezoid (f64)",
    daqFiltTrapFixed: "Trapezoid (Q24 Fixed)",
    daqFiltCrRc: "CR-RC^n Shaper",
    daqFiltMa: "Moving Average",
    daqLblRise: "Rise",
    daqLblFlat: "Flat Top",
    daqLblTrig: "Trigger",
    daqTrigDcfd: "dCFD (Constant Fraction)",
    daqTrigLed: "Leading Edge",
    daqLblThresh: "Thresh (mV)",
    daqLblBlr: "BLR",
    ttlDaqBlr: "Exponential baseline restorer (BLR)",
    daqLblTdcPs: "TDC LSB (ps)",
    daqLblMofN: "M / 4",
    daqLblCoincWin: "Window (ns)",
    daqLblVeto: "Veto",
    ttlDaqVeto: "Anti-coincidence veto channel",
    btnRunDaq: "▶ Run DAQ / DSP",
    btnDaqUseSpice: "Feed SPICE Waveform",
    ttlDaqUseSpice: "Pass the active study TIA/SPICE waveform through ADC→FPGA→TDC",
    daqWaveTitle: "Raw Analog vs ADC Digitized vs FPGA Filtered Waveform",
    daqLgRaw: "Raw Analog (mV)",
    daqLgDigitized: "ADC Digitized",
    daqLgFiltered: "FPGA Filtered",
    daqLgTriggers: "Triggers (dCFD/LED)",
    daqEnergyTitle: "Energy / Pulse-Height Histogram",
    daqTimeTitle: "TDC Arrival-Time Histogram",
    daqMsgRunning: "Running DAQ / DSP chain…",
    daqMsgDone: "Done",
    daqMsgNoStudyWave: "No active study TIA/SPICE waveform yet; fell back to synthetic TIA train.",
    lblDaq: "DAQ / DSP",
    daqMetricAdc: "ADC (ENOB & SINAD)",
    daqMetricDsp: "FPGA DSP & Trigger",
    daqMetricEnergy: "Energy Histogram",
    daqMetricTdc: "TDC Timing",
    daqMetricCoinc: "M-of-N + Veto Trigger",
    daqAxisCounts: "Counts",
    tabImaging: "Imaging (Tomography)",
    ttlTabImaging: "Tomographic reconstruction: FBP / OSEM / muon scattering (df-imaging)",
    imgLblMode: "Mode",
    imgLblN: "Size (px)",
    imgLblAngles: "Angles",
    imgLblFilter: "Filter",
    imgLblMethod: "Method",
    imgLblIter: "Iterations",
    imgLblSubsets: "Subsets",
    imgLblSeed: "Seed",
    imgLblVoxel: "Voxel (mm)",
    imgLblMomentum: "Muon p (MeV/c)",
    imgLblTracks: "Tracks",
    imgLblColormap: "Colormap",
    imgLblAxis: "Slice axis",
    imgLblSlice: "Slice",
    btnRunImaging: "▶ Run Imaging",
    btnImgUploadCsv: "↑ Upload Data CSV",
    btnImgImportRoot: "↑ Import ROOT (.root)",
    imgRootNeedPath: "Enter a workspace-relative .root file path first (e.g. runs/sim.root).",
    imgMsgRootDone: "Reconstructed CERN ROOT data",
    imgUploadMuonUnsupported: "CSV upload supports FBP/OSEM sinograms, Compton list-mode, and 12-col muon tracks.",
    imgMsgUploadedDone: "Reconstructed uploaded CSV data",
    imgViewTitle: "Reconstructed Image (slice)",
    imgProfilesTitle: "Row / Column Profiles",
    imgMsgRunning: "Running reconstruction…",
    imgMsgDone: "Done",
    imgEmpty: "No image yet — click “Run”.",
    imgMetricDims: "Dims",
    imgMetricPsnr: "PSNR (dB)",
    imgMetricSsim: "SSIM",
    imgMetricStats: "Min / Mean / Max",
    imgMetricMuons: "Muon tracks / PoCA vertices",
    imgMetricIterations: "Iterations",
    imgAxisRow: "Row profile",
    imgAxisCol: "Column profile",
    tabRadiation: "Radiation & Ageing",
    ttlTabRadiation: "Radiation damage & ageing (df-radiation): flux/dose profile, DCR/LCE/resolution/CTR, EOL threshold",
    radLblScint: "Scintillator",
    radLblParticle: "Particle",
    radPartNeutron: "1 MeV Neutron",
    radPartProton: "Proton",
    radPartGamma: "Gamma",
    radPartElectron: "Electron",
    radLblAlpha: "α_ref",
    radLblTauRef: "τ_ref (s)",
    radLblEa: "E_a (eV)",
    radLblSigma: "σ_peak (1/cm·Gy)",
    radLblKly: "k_LY (1/Gy)",
    radLblPathCm: "Path (cm)",
    radLblLce0: "LCE₀",
    radLblRes0: "FWHM₀ (%)",
    radLblCtr0: "CTR₀ (ps)",
    radLblEolDcr: "EOL DCR (kHz)",
    radLblEolLce: "EOL LCE Ratio",
    radLblEolRes: "EOL FWHM (%)",
    radLblEolCtr: "EOL CTR (ps)",
    btnRunRadiation: "▶ Run Ageing",
    btnRadPreset5yr: "5-Yr LYSO+SiPM",
    btnRadAddStep: "+ Add Step",
    btnRadResetSteps: "Reset Profile",
    radProfileTitle: "Flux / Dose Time-Profile Editor",
    radProfileHint: "One step per line: duration_days, flux_[1/cm²·s], dose_rate_[Gy/s], temp_K",
    radProfilePh: "duration_days, flux_cm2_s, dose_rate_gy_s, temp_K",
    radDcrTitle: "SiPM DCR Degradation vs Time (kHz)",
    radLceTitle: "LCE / LY / PDE Degradation vs Time",
    radResTitle: "Energy Resolution FWHM (%) Degradation",
    radCtrTitle: "Timing Resolution CTR (ps) Degradation",
    radMsgRunning: "Computing radiation ageing…",
    radMsgDone: "Done",
    radEmpty: "No ageing curve yet — click “Run Ageing”.",
    radEolOk: "✓ End-of-Life (EOL) OK — All metrics stay within limits over {years} yr.",
    radEolBreach: "⚠ End-of-Life (EOL) Threshold Exceeded: first breach [{metric}] at {years} yr ({days} d).",
    radMetricDcr: "Final DCR (T_ref) & ΔV_bd",
    radMetricLce: "Final LCE & LY Ratio",
    radMetricRes: "Final Energy Resolution",
    radMetricCtr: "Final CTR (Timing)",
    radMetricDose: "Effective Dose & Fluence",
    radMetricEol: "End-of-Life (EOL) Status",
    radAxisYears: "Years",
    radLgEol: "EOL Threshold",
    radSyntheticNote: "Note: Default damage coefficients are synthetic 5-year scenario parameters; library presets default to 0.0 (NOT MEASURED) until calibrated.",
    radErrEmptyProfile: "Enter at least one valid step row in the profile editor (duration_days, flux, dose_rate, temp_K).",
    tabNeutron: "Neutron & PSD",
    ttlTabNeutron: "Neutron & PSD (df-neutron): 2D PSD density map, FoM calculator, and moderator thickness scan",
    neutLblMode: "Mode",
    neutModePsd: "2D PSD Density Map",
    neutModeFom: "FoM Calculator",
    neutModeMod: "Moderator Thickness Scan",
    neutLblEvents: "Events / Class",
    neutLblNoise: "Noise σ",
    neutLblEBins: "E Bins",
    neutLblRBins: "Ratio Bins",
    neutLblMat: "Moderator",
    neutMatWater: "Water (H₂O)",
    neutMatGraphite: "Graphite",
    neutMatCustom: "Custom",
    neutLblPoints: "Points",
    neutLblSeed: "Seed",
    btnRunNeutron: "▶ Run Neutron / PSD",
    btnNeutUploadCsv: "↑ Upload Waveforms CSV",
    neutLblBase: "Baseline (N)",
    neutLblShortGate: "Short Gate (N)",
    neutLblSplit: "PSD Cut",
    neutMsgCsvDone: "Analyzed uploaded waveform CSV",
    imgLblEvents: "Events",
    imgLblEres: "ΔE FWHM @662 keV (%)",
    imgViewTitleCompton: "LM-MLEM image (source plane, + true sources)",
    imgProfilesTitleCompton: "Single-pass cone back-projection + ARM distribution",
    imgArmTitle: "Angular resolution measure (ARM)",
    imgMetricCones: "Compton cones",
    imgMetricGenerated: "photons generated",
    imgMetricArm: "ARM FWHM",
    imgMetricPeakErr: "Peak → nearest source",
    tabPcb: "PCB Design",
    pcbLblBoard: "Board",
    pcbAnHeading: "Analysis",
    pcbAnSub: "TIA carrier board: placement, routing, parasitic extraction, pulse impact and Gerber output.",
    pcbBoardCarrier: "LYSO SiPM + fast TIA carrier",
    pcbBoardFaulty: "Deliberately faulty board (DRC demo)",
    pcbLblStackup: "Stackup",
    pcbStack2: "2-layer FR-4",
    pcbStack4: "4-layer FR-4 (GND plane)",
    pcbLblRouter: "Router",
    pcbLblSilk: "Silkscreen",
    btnPcbSyncProj: "⇄ Sync Project",
    btnRunPcb: "▶ Place, Route &amp; Check",
    pcbLblComp: "Component",
    btnPcbRotate: "↻ 90°",
    pcbTipRotate: "Rotate selected component 90° (R)",
    btnPcbApplyMove: "Move &amp; Re-Route",
    btnPcbResetLayout: "Reset Layout",
    btnPcbSaveLayout: "💾 Save JSON",
    btnPcbLoadLayout: "📂 Load JSON",
    pcbMsgLayoutSaved: "Layout saved as JSON",
    pcbMsgLayoutLoaded: "Layout loaded from JSON ({n} components)",
    pcbErrLayoutJson: "Invalid layout JSON file: {detail}",
    pcbCollisionComp: "⚠ Collision: {comp} ↔ {others}",
    pcbCollisionEdge: "⚠ Board edge clearance violation: {comp}",
    btnPcbParts: "🔍 Find Component",
    pcbTipParts: "Find and add a component (A while the board view has focus)",
    partsTitle: "Find and Add Component",
    partsClose: "Close (Esc)",
    partsQueryLbl: "Search for",
    partsQueryPh: "MPN, name, LCSC no. or footprint",
    partsSearch: "Search",
    partsSource: "Source",
    partsSrcAll: "All sources",
    partsSrcLocal: "Local library",
    partsSrcKicad: "KiCad",
    partsSrcJlc: "JLCSearch (LCSC)",
    partsSrcEasyeda: "EasyEDA/LCSC",
    partsSrcSample: "Synthetic sample",
    partsKind: "Type",
    partsKindAny: "Any",
    partsSymbol: "Symbol",
    partsFootprint: "Footprint",
    partsPkgPh: "e.g. SOT-23",
    partsCatAll: "All",
    partsCatNone: "(not in source)",
    partsResults: "Search results",
    partsShown: "Showing {n} of {total} results",
    partsStockShort: "stock {n}",
    partsSearching: "Searching…",
    partsLoading: "Loading preview…",
    partsFound: "results: {n}",
    partsNone: "not found",
    partsIndexPartial: "partial index: {n}/{total} libraries; repeat the search to continue",
    partsRetry: "Try again",
    partsSearchLocal: "Search the local library",
    partsHintStart: "Type and press Enter to search. The network is used only when you search.",
    partsNotFound: "Not found. Try another name, footprint or source.",
    partsNoResultErr: "No result; the reason is shown above.",
    partsFilteredOut: "None of the {n} results match the filters.",
    partsPickHint: "Pick a result on the left to preview it.",
    partsNotInSource: "not in source",
    partsMpn: "MPN",
    partsManufacturer: "Manufacturer",
    partsPackage: "Package",
    partsCategory: "Category",
    partsDescription: "Description",
    partsLcsc: "LCSC no.",
    partsStock: "Stock",
    partsPrice: "Unit price (as reported)",
    partsDatasheet: "Datasheet",
    partsCourtyard: "Courtyard",
    partsLicense: "License",
    partsUnit: "Unit",
    partsSkipped: "{n} drawing items are not shown in the preview (they stay in the file).",
    partsCustomPads: "{n} custom-shaped pads are shown as their bounding box.",
    partsNotes: "Source notes ({n}, in Turkish)",
    parts3d: "3D model",
    parts3dReady: "present ({fmt}, {kb} kB)",
    parts3dAvailable: "available; downloaded when you add the part",
    parts3dReferenced: "the source only names a file, not downloaded: {file}",
    partsCheckOk: "Pins and pads match ({pins} pins, {pads} pads)",
    partsCheckPartial: "Pins and pads could not be compared",
    partsCheckBad: "Consistency problems found",
    partsIssNoPins: "The symbol has no pins",
    partsIssPinNumber: "A symbol pin has no number",
    partsIssNoSymbol: "Symbol not in source",
    partsIssNoFootprint: "Footprint not in source",
    partsIssPadSize: "Pad size is not above zero",
    partsIssUnit: "Size is suspiciously large for mm",
    partsIssDrill: "Drill is not smaller than the pad",
    partsIssCourtyard: "The footprint has no courtyard",
    partsIssPinNoPad: "Pins without a pad",
    partsIssPadNoPin: "Pads without a symbol pin",
    partsIssThermal: "Thermal pad (not matched)",
    partsAcceptMismatch: "I have seen the problems, add anyway",
    partsInstall: "Download and add to library",
    partsInstallPlace: "Download and Add to Project",
    partsPlace: "Add to Project",
    partsAddBom: "Add to BOM",
    partsAdding: "Adding…",
    partsMsgStored: "Stored in the local library ({id}); BOM row added",
    partsMsgBom: "BOM row added ({id})",
    partsBomTitle: "BOM: {rows} rows, {n} parts",
    partsBomEmpty: "The BOM is empty.",
    partsBomNote: "The list is kept in this browser.",
    partsBomCsv: "⬇ BOM CSV",
    partsBomRemove: "Remove row",
    partsRefs: "References",
    partsNoPlace: "Footprint not in source: this part cannot be placed on the board.",
    partsMsgLibrary: "In the local library: {id}",
    partsBomDocTitle: "BOM of this document: {rows} rows, {n} parts",
    partsBomDocNote: "Made from the parts on the board and saved with the document.",
    partsQty: "Qty",
    partsValue: "Value",
    partsConsentTitle: "Symbol and footprint need your EasyEDA/LCSC consent",
    partsConsentCheck: "I have read the terms; my use is personal and non-commercial",
    partsConsentAccept: "Accept and preview",
    partsConsentUnavailable: "EasyEDA consent cannot be stored (no settings location); this source stays off.",
    partsErrEmpty: "type something to search for",
    partsErrServer: "the DetForge server cannot be reached",
    partsErrNotFound: "not found at the source",
    partsErrMismatch: "consistency problem; adding needs your confirmation",
    partsErrTooLarge: "the answer exceeds the size limit",
    partsErrRate: "rate limited; wait a little and try again",
    partsErrUpstream: "the source gave an unexpected answer",
    partsErrOffline: "offline; the local library still works",
    partsErrConsent: "EasyEDA consent required",
    partsErrOther: "the request failed",
    partsSrcNexar: "Nexar (Octopart)",
    partsSrcDigikey: "DigiKey",
    partsSrcMouser: "Mouser",
    partsSrcManual: "Entered by hand",
    partsSrcKeyNote: "Sources with a key use your quota; they are searched only when selected.",
    partsKeyOff: "Off, no key configured: {list}",
    partsErrKeyMissing: "no API key configured",
    partsErrKeyRejected: "the API key was not accepted",
    partsErrInput: "input missing or invalid",
    partsErrExists: "a hand-made part with this name exists",
    partsSnapMagic: "Search on SnapMagic ↗",
    partsSnapMagicTip: "Opens the search on the SnapMagic site in a new tab; DetForge takes no data from it.",
    partsLifecycle: "Lifecycle",
    partsProductPage: "Product page",
    partsParams: "Parameters ({n})",
    partsSearchOnly: "This source gives search results and parameters only, no symbol or footprint.",
    partsManualOpen: "Create part by hand",
    partsManualFrom: "Create from the datasheet",
    partsManualTitle: "Create a part from its datasheet",
    partsManualVerify: "Verify by hand",
    partsManualVerifyText: "Pad sizes are an approximate IPC-7351 calculation. Compare them with the recommended land pattern in the datasheet before production.",
    partsManualStep1: "1. Identity",
    partsManualStep2: "2. Pin table",
    partsManualStep3: "3. Package dimensions",
    partsManualStep4: "4. Check and save",
    partsManualBack: "Back",
    partsManualNext: "Next",
    partsManualCancel: "Back to search",
    partsManualReset: "Clear the form",
    partsManualSave: "Save to the local library",
    partsManualOverwrite: "Overwrite the existing part",
    partsManualName: "Part name (required)",
    partsManualRefdes: "Reference letter",
    partsManualSheetUrl: "Datasheet link",
    partsManualSheetRef: "Datasheet page / table / revision",
    partsManualPkgName: "Footprint name",
    partsManualPinNo: "No.",
    partsManualPinName: "Name",
    partsManualPinType: "Electrical type",
    partsManualPinAdd: "+ Add pin",
    partsManualPinDel: "Remove pin",
    partsManualPaste: "Paste from a table",
    partsManualPasteHint: "One pin per line: number, name, type (separated by tab, comma or semicolon). The type may be empty.",
    partsManualPasteUse: "Replace the pin table with this",
    partsManualPasteBad: "Lines that could not be read: {list}",
    partsManualPins: "pins: {n}",
    partsManualKind: "Package form",
    partsManualGull: "Gull-wing leads (SOIC, SOT, QFP)",
    partsManualNoLead: "No leads (DFN, QFN)",
    partsManualChip: "Two-terminal chip (R, C)",
    partsManualHole: "Through hole (DIP, header)",
    partsManualDensity: "Density level",
    partsManualDensityA: "A: largest pads",
    partsManualDensityB: "B: nominal",
    partsManualDensityC: "C: smallest pads",
    partsManualPerSide: "Positions on the left/right side",
    partsManualPerEnd: "Positions at the bottom/top (0 = two-sided)",
    partsManualColumn: "Holes in one column",
    partsManualColumns: "Columns",
    partsManualColSpacing: "Column spacing (mm)",
    partsManualDrill: "Hole diameter (mm)",
    partsManualPadDia: "Pad diameter (mm)",
    partsManualSkip: "Positions without a lead (e.g. 5)",
    partsManualPitch: "Pitch e (mm)",
    partsManualSpan: "L: over the lead tips (mm)",
    partsManualSpanEnd: "L bottom/top (empty = same)",
    partsManualLeadLen: "T: soldered length (mm)",
    partsManualLeadWid: "W: lead width (mm)",
    partsManualBodyX: "Body X, largest (mm)",
    partsManualBodyY: "Body Y, largest (mm)",
    partsManualEp: "Thermal pad X × Y (mm, empty = none)",
    partsManualEpNo: "Thermal pad number",
    partsManualMin: "min",
    partsManualMax: "max",
    partsManualOrder: "Positions start at the top left and count counter-clockwise. Point or comma works as decimal separator.",
    partsManualLand: "Pad calculation",
    partsManualLandSides: "Left/right: Z {z}, G {g}, X {x} mm",
    partsManualLandEnds: "Bottom/top: Z {z}, G {g}, X {x} mm",
    partsManualGoals: "Goals: toe {toe}, heel {heel}, side {side}, courtyard {cy} mm; F {f}, P {p} mm",
    partsManualGap: "Narrowest pad gap: {n} mm",
    partsManualUserPads: "Hole and pad diameters are the values you entered.",
    partsManualBadNumber: "Not a number: {field}",
    panelEnlarge: "Enlarge panel",
    panelRestore: "Restore panel size (Esc)",
    pcbTipUndo: "Undo last move (Ctrl+Z)",
    pcbTipRedo: "Redo move (Ctrl+Y)",
    pcbTipZoomIn: "Zoom in (+)",
    pcbTipZoomOut: "Zoom out (-)",
    btnPcbFit: "Fit",
    pcbLblGrid: "Grid",
    pcbKeysHint: "wheel: zoom · drag empty area: pan · arrows: nudge 0.5 mm · R: rotate 90°",
    pcbMoveHint: "Drag components directly on the board with your mouse or enter coordinates to re-route.",
    btnPcbDownloadZip: "⬇ Gerber ZIP",
    btnPcbDownloadKicad: "⬇ KiCad (.kicad_pcb)",
    btnPcbDownloadSvg: "⬇ SVG",
    pcbMsgSynced: "Synced R_f / BW / Q from active project",
    pcbMsgNoProj: "Active project has no R_f / BW / Q parameters",
    pcbMsgZipDone: "Downloaded Gerber + KiCad ZIP",
    pcbMsgKicadDone: "Downloaded KiCad (.kicad_pcb)",
    pcbMsgSvgDone: "Downloaded board SVG",
    pcbDragTip: "Drag to reposition",
    pcbMsgRunFirst: "Run PCB layout first",
    pcbLayoutTitle: "Board layout · airwires → routed copper",
    pcbLegend: "red F.Cu · blue B.Cu · white via · orange pad",
    pcbPulseTitle: "TIA output pulse: ideal vs with extracted parasitics",
    pcbPulseTitleFaulty: "DRC violations (rule, net, measured / required)",
    pcbNetsTitle: "Net parasitics (trace + via R/L/C)",
    pcbViolTitle: "DRC violation list",
    pcbGerberTitle: "Fabrication output · RS-274X Gerber + Excellon",
    pcbNote: "Note: the board, placement and stackup are built-in examples; parasitics come from analytic trace/via models and the TIA pulse from a behavioural model. Not yet validated against measurements.",
    pcbMsgRunning: "Placing, routing and checking…",
    pcbMsgDone: "Done",
    pcbStepPlace: "Placement",
    pcbStepAir: "Airwires",
    pcbStepRoute: "Routing",
    pcbStepDrc: "DRC",
    pcbStepPar: "Parasitics",
    pcbStepPulse: "Pulse impact",
    pcbStepGerber: "Gerber",
    pcbMBoard: "Board",
    pcbMRouting: "Routing",
    pcbMDrc: "DRC",
    pcbMDetIn: "det_in net",
    pcbMTiming: "Timing shift (2-layer)",
    pcbMTiming4: "4-layer (GND plane)",
    pcbMCoupling: "Feedback coupling det_in ↔ v_out",
    pcbCntAir: "Airwires",
    pcbCntCross: "crossings",
    pcbNetHint: "Click a net to highlight only that net on the board (click again to clear).",
    pcbAdviceTitle: "Layout advice (df-pcb rule-based analysis)",
    pcbAdvice2: "Current 2-layer board",
    pcbAdvice4: "Same placement, 4-layer",
    pcbRinging: "Ringing makes the edge steeper: rise time {board} ns instead of {bare} ns. Not a timing gain.",
    pcbAdviceFaulty: "This board ships with deliberate faults to show DRC; first violation per rule code:",
    pcbDrcPass: "PASS",
    pcbDrcFail: "FAIL",
    pcbErrors: "errors",
    pcbWarnings: "warnings",
    pcbColNet: "Net",
    pcbColLen: "Length (mm)",
    pcbColSeg: "Segments",
    pcbColVia: "Vias",
    pcbColRule: "Rule",
    pcbColMsg: "Detail",
    pcbCurveIdeal: "ideal (no parasitics)",
    pcbCurve2: "2-layer parasitics",
    pcbCurve4: "4-layer parasitics",
    pcbFiles: "files",
    pcbDrillHits: "drill hits",
    neutFomTitle: "FoM Calculator Inputs (Q_tail / Q_total Values)",
    neutFomHint: "Enter numbers separated by commas, spaces, or newlines",
    btnNeutFomDemo: "Load EJ-309 / CLYC Sample",
    neutLblFomN: "Neutron Values (e.g. EJ-309)",
    neutLblFomG: "Gamma Values (e.g. CLYC)",
    neutFomPh: "0.41, 0.43, 0.42, ...",
    neutMainTitlePsd: "2D PSD Density Map (Q_tail / Q_total vs Energy [MeV])",
    neutSideTitlePsd: "Q_tail / Q_total Projection (Neutron vs Gamma)",
    neutMainTitleFom: "Neutron vs Gamma Distribution & FoM Separation",
    neutSideTitleFom: "Gaussian Approximation (μ ± FWHM/2)",
    neutMainTitleMod: "Thermal Flux & Fermi Age vs Moderator Thickness",
    neutSideTitleMod: "MC vs Analytic Mean Neutron Energy [MeV]",
    neutSyntheticNote: "Note: The 2D PSD map uses a flat [E_min, E_max] spectrum and synthetic EJ-309/CLYC pulse shapes; Bonner sphere response is NOT MEASURED yet.",
    neutMsgRunning: "Computing Neutron & PSD…",
    neutMsgDone: "Done",
    neutEmpty: "No result yet — click “Run Neutron / PSD”.",
    neutMetricFom: "Separation FoM",
    neutMetricNeutron: "Neutron (μ ± σ)",
    neutMetricGamma: "Gamma (μ ± σ)",
    neutMetricEvents: "Events / Grid",
    neutMetricFlux: "Thermal Flux Φ(d_max)",
    neutMetricAge: "Fermi Age (d_max)",
    neutMetricMcMean: "MC / Analytic E(d_max)",
    neutMetricLambda: "Diffusion Length Λ",
    neutAxisEnergy: "Energy [MeV]",
    neutAxisRatio: "Q_tail / Q_total",
    neutAxisCounts: "Counts",
    neutAxisDepth: "Thickness d [cm]",
    neutAxisFlux: "Thermal Flux Φ",
    neutAxisMeanE: "Mean E [MeV]",
    neutLgNeutron: "Neutron (EJ-309)",
    neutLgGamma: "Gamma (CLYC)",
    neutLgFlux: "Thermal Flux Φ(d)",
    neutLgAge: "Fermi Age [cm²]",
    neutLgMc: "MC Mean E",
    neutLgAnalytic: "Analytic E₀·e^(-Σ_s·d/2)",
    neutFomUndefined: "Undefined (<2 finite values or zero FWHM)",
    tabSpectro: "Adv. Spectroscopy & N42.42",
    ttlTabSpectro: "Advanced Spectroscopy & ANSI N42.42 (df-spectro): interactive peak labeling, Bayesian isotope ID, N42.42 upload/download, and Currie MDA table",
    specAdvLblPreset: "Source",
    specAdvPresetCsCo: "Cs-137 + Co-60 (Mixed)",
    specAdvPresetCs: "Cs-137 (661.7 keV)",
    specAdvPresetCo: "Co-60 (1173 / 1332 keV)",
    specAdvPresetEu: "Eu-152 (Multi-Line)",
    specAdvPresetBa: "Ba-133 (81–356 keV)",
    specAdvPresetAm: "Am-241 (59.5 keV)",
    specAdvPresetNorm: "NORM (K-40 + Th-232 + Ra-226)",
    specAdvPresetBg: "Background Only (False Alarm Test)",
    specAdvLblPeakCounts: "Peak Counts",
    specAdvLblBgCounts: "Background",
    specAdvLblCompton: "Compton",
    specAdvLblSeed: "Seed",
    btnRunSpectro: "▶ Analyze Spectrum",
    specAdvScaleLin: "Scale: Lin",
    specAdvScaleLog: "Scale: Log",
    specAdvLblTol: "±Tol (keV)",
    specAdvLblEff: "Eff. ε",
    specAdvLblLive: "Live Time (s)",
    specAdvLblArea: "Area (cm²)",
    specAdvLblHypermet: "Hypermet EMG Fit",
    specAdvLblAutoCal: "Auto-Calibrate (Cs/Co)",
    btnSpectroUpload: "↑ Upload Spectrum (.csv/.mca/.spe/.chn)",
    btnSpectroN42Upload: "↑ Upload N42.42",
    btnSpectroN42Download: "↓ Download N42.42",
    btnSpectroN42Parse: "Validate XML",
    specAdvSpecTitle: "Gamma Spectrum & Interactive Peak Labeling",
    specAdvSpecHint: "Click the spectrum or a table row to select a peak",
    specAdvLgCounts: "Raw Counts",
    specAdvLgSmooth: "SG Smooth",
    specAdvLgPeaks: "Peak",
    specAdvLgCompton: "Compton / Backscatter",
    specAdvConfTitle: "Isotope Confidence Bars (Bayesian Posterior)",
    specAdvConfThreshold: "Threshold: 50%",
    specAdvPeaksTitle: "Interactive Peak Labeling Table",
    specAdvPeaksHint: "Click a row to select the peak; assign a library isotope or custom label",
    specAdvLblSelectedPeak: "Selected:",
    specAdvPeakNone: "—",
    specAdvLblAssignIso: "Isotope",
    specAdvIsoCustom: "Custom / Free",
    specAdvLblCustomLabel: "Label",
    specAdvPhCustomLabel: "e.g. Cs-137 (662)",
    btnSpectroApplyLabel: "Apply Label",
    btnSpectroClearLabels: "Reset",
    specAdvColIdx: "#",
    specAdvColEnergy: "Energy [keV]",
    specAdvColArea: "Area [counts]",
    specAdvColFwhm: "FWHM [keV]",
    specAdvColFit: "Hypermet",
    specAdvColLabel: "Label / Isotope",
    specAdvColCompton: "Compton / Backscatter [keV]",
    specAdvMdaTitle: "Currie MDA Table (1968, 95% CL)",
    specAdvMdaHint: "L_C = 1.645√(2B) · L_D = 2.71 + 4.65√B",
    specAdvColIso: "Isotope",
    specAdvColYield: "Yield I_γ",
    specAdvColBg: "Background B",
    specAdvColStatus: "Status",
    specAdvN42Title: "ANSI N42.42 XML (Round-Trip)",
    specAdvN42Hint: "Edit inline or upload a .n42/.xml file to import",
    specAdvN42Ph: "<N42_42_Spectra source=\"DetForge\">...</N42_42_Spectra>",
    specAdvSyntheticNote: "Note: The default spectrum uses a synthetic Poisson + Klein–Nishina Compton model; absolute H*(10) and real-detector N42.42 validation require field calibration (real experimental spectra are NOT MEASURED yet).",
    specAdvMsgRunning: "Running spectroscopy & N42.42 analysis…",
    specAdvMsgDone: "Done",
    specAdvEmpty: "No result yet — click “Analyze Spectrum”.",
    specAdvAlarmOk: "✓ Confident Isotope ID: {iso} (posterior {pct}%, threshold ≥ {thr}%).",
    specAdvAlarmWarn: "⚠ False Alarm / Weak Signal: top posterior {pct}% < {thr}% threshold (background-only or ambiguous peak).",
    specAdvAlarmImport: "✓ Imported N42.42 XML ({source}): {n} isotope record(s) validated.",
    specAdvMetricTopIso: "Top Isotope",
    specAdvMetricPeaks: "Detected Peaks",
    specAdvMetricAlarm: "ID / False Alarm",
    specAdvMetricDose: "Ambient Dose Rate H*(10)",
    specAdvMetricMda: "Primary Currie MDA",
    specAdvStatusDetected: "Detected (> L_C)",
    specAdvStatusBelowLc: "< L_C",
    specAdvStatusFalseAlarm: "False Alarm",
    specAdvStatusConfident: "Confident",
    specAdvFitYes: "EMG ✓",
    specAdvFitNo: "Gauss",
    specAdvUnlabeled: "Unlabeled",
    specAdvAxisEnergy: "Energy [keV]",
    specAdvAxisCounts: "Counts / Channel",
    specAdvAxisLogCounts: "log₁₀(Counts + 1)",
    specAdvAxisPosterior: "Bayesian Posterior [%]",
    specAdvN42RoundtripOk: "✓ N42.42 round-trip verified",
    specAdvN42RoundtripWarn: "⚠ N42.42 round-trip mismatch",
    specAdvN42Imported: "N42.42 imported",
    specAdvN42Exported: "N42.42 downloaded",
    specAdvN42EmptyXml: "Paste or upload a valid N42.42 XML document first.",
    specAdvSelectPeakFirst: "Select a peak from the chart or table first.",
    specAdvAlarmMix: "✓ Multi-Isotope Mixture Detected: {pair} (combined posterior {sum}% ≥ {thr}%).",
    specAdvStatusMixture: "Mixture",
    catGeo: "Geometry & Physics",
    catElec: "Electronics & DAQ",
    catSpec: "Spectroscopy & MCA",
    catAdv: "Advanced Engines",
    catStudy: "Studies & Calibration",
    catTools: "Analysis & Tools",
    catAll: "All (22)",
    ttlCatAll: "Show all 22 tabs together / show active category only",
    ttlExpModel: "Early-stage model; not validated against measurements.",
    cadExpNote: "Parametric CAD feature tree and CSG booleans are experimental.",
    btnInspectorHide: "Settings",
    ttlInspectorToggle: "Hide / show Settings panel",
    msgRootNoFile: "No Geant4 step2_hits.root found yet — run Fidelity → LOD-1 or LOD-2 first, or enter a .root file path.",
    msgSpecOnePoint: "Analyzed with 1-point proportional scale (0 → {kev} keV).",
    anTplLightCollectionTitle: "Light collection efficiency & photoelectron statistics",
    anTplLightCollectionDesc: "Computes optical photon yield (ph/keV), photoelectron yield (p.e./keV), and total detection efficiency (p.e./ph = LCE × PDE) per interaction type from per-event counts, separating effective PDE from project LCE. Compares the photopeak Poisson limit (2.355/√N) and excess noise factor against measured energy resolution.",
    anTplMcaCalibrationTitle: "MCA energy calibration (mV → keV)",
    anTplMcaCalibrationDesc: "Fits linear and quadratic pulse-height vs. deposited-energy curves (excluding rail-clipped events), reporting gain, offset, integral non-linearity, and residuals. Also computes a two-point calibration using known gamma lines (default: source photopeak + origin) and exports a keV-calibrated spectrum.",
    anTplPhotopeakFwhmTitle: "Photopeak Gaussian fit & energy resolution (FWHM)",
    anTplPhotopeakFwhmDesc: "Locates the highest-energy prominent peak in the MCA spectrum, re-histograms per-event pulse heights with fixed bins per σ, and fits a Gaussian + linear background (Poisson-weighted, window updated over 3 passes); reports mean, σ, FWHM, resolution (FWHM/mean), uncertainties, and χ²/ndf alongside the engine fit.",
    anTplPulseShapeTitle: "Pulse shape: rise/fall time & CFD timing",
    anTplPulseShapeDesc: "Extracts baseline, amplitude, 10–90% rise time, 90–10% fall time, time-over-threshold (ToT), leading-edge, and delayed-attenuated CFD zero-crossing times from the sample waveform, plus timing jitter per unit noise (ns/mV) from slope and per-event τ_rise/τ_fall distributions.",
    anTplSweepCompareTitle: "Parameter sweep comparison plots",
    anTplSweepCompareDesc: "Plots parameter-sweep metrics (photopeak centroid, FWHM, energy resolution, mean charge, clipped events) versus the swept variable, computes log-log sensitivity (d ln y / d ln x), and marks the best unclipped resolution. Overlays additional sweep runs via COMPARE_RUNS.",
    anTplSetPhotopeakWindowKev: "Photopeak event selection: |E − E_source| < window (default 5 keV)",
    anTplSetLinesKev: "Calibration lines (keV); defaults to the source energy when empty",
    anTplSetBinKev: "Calibrated keV spectrum bin width (default 5)",
    anTplSetClipMargin: "Peaks above this fraction of the rail voltage count as clipped (default 0.995)",
    anTplSetWindowSigma: "Fit window: peak ± WINDOW_SIGMA·σ (default 2.5)",
    anTplSetMinPeakFraction: "Minimum peak candidate height relative to the tallest bin (default 0.2)",
    anTplSetBinsPerSigma: "Fit histogram bins per σ (default 4); independent of project MCA binning",
    anTplSetCfdFraction: "CFD attenuation fraction f (default 0.3)",
    anTplSetCfdDelayNs: "CFD delay in ns; uses measured rise time when empty (None/≤0)",
    anTplSetLeThresholdMv: "Leading-edge and ToT threshold (default 5% of amplitude)",
    anTplSetCompareRuns: "Additional sweep run IDs to overlay (from the same runs/ directory), default empty",
    anTplSetLogX: "Use logarithmic parameter axis (default: auto when values span >10×)",
    anTplSetMaxNearRailPct: "Points with more than this percentage of peaks near rail count as clipped (default 1)",
    ftTitle: "Supported file types",
    ftLoading: "loading…",
    ftColType: "Type",
    ftColExt: "Extensions",
    ftColUsage: "Used in",
    ftColNote: "Note / example",
    ftUnsupported: "unsupported",
    ftFooterNote: "Uploading an unsupported file reports this table in the error message. Details: docs/manual/dosya-turleri.md",
    ftLoadFailed: "Failed to load list (is the server running?).",
    geoShapeLabel: "Shape",
    geoUnitLabel: "Unit",
    shieldApertureTitle: "Empty = full slab",
    msgHwCsvLoaded: "✓ Hardware CSV loaded: {name}",
    msgCatalogAdded: "✓ Added to catalog: {id} ({path})",
    hwHvPlateauCsv: "HV Plateau CSV",
    aboutChangelogMissing: "CHANGELOG.md not found.",
    aboutChangelogEmpty: "(empty)",
    aboutVersionLoadFailed: "Failed to load version info (is the server running?).",
    ucmpTitle: "Compare my measurement",
    ucmpExpNote: "Experimental qualitative comparison workflow: uploaded measurements are never fit inputs; the gate stays closed while required setup fields are missing.",
    ucmpBtnRun: "▶ Compare Measurement",
    ucmpBtnRunning: "⏳ Comparing…",
    ucmpBtnFile: "📂 Upload Measurement",
    ucmpNoFile: "No file selected (.csv, .mca, .json, .n42, .chn)",
    ucmpLblRun: "Simulation Run",
    ucmpNoRuns: "— no archived study runs —",
    ucmpLblRole: "Dataset Role",
    ucmpRoleCalib: "Calibration",
    ucmpRoleVal: "Validation",
    ucmpLblStudyId: "Study ID",
    ucmpPhStudyId: "default",
    ucmpLblPreset: "Setup",
    ucmpPresetActive: "Active project setup",
    ucmpPresetLyso: "LYSO 3×3×20 mm + SiPM (29.5 V, 21 °C)",
    ucmpPresetNai: "NaI(Tl) + PMT (950 V, 22 °C)",
    ucmpPresetLabr3: "LaBr₃:Ce + SiPM (55 V, 20 °C)",
    ucmpPresetCustom: "Custom setup",
    ucmpLblCrystal: "Crystal",
    ucmpPhCrystal: "e.g. LYSO 3x3x20 mm",
    ucmpLblSensor: "Sensor",
    ucmpPhSensor: "e.g. SiPM 3x3 mm",
    ucmpLblBias: "Bias [V]",
    ucmpLblTemp: "Temperature [°C]",
    ucmpLblElec: "Electronics",
    ucmpPhElec: "optional (e.g. Fast TIA)",
    ucmpLblNorm: "Normalization",
    ucmpNormArea: "Area (integral)",
    ucmpNormPeak: "Peak height",
    ucmpNormLs: "Least squares (χ²)",
    ucmpNormLive: "Live-time ratio",
    ucmpNormNone: "Unscaled (1.0×)",
    ucmpLblAlign: "Align photopeak",
    ucmpStatusIdle: "Upload a measurement file, choose setup and dataset role (calibration/validation), then press Compare.",
    ucmpNeedFile: "Select a measurement file first (.csv, .mca, .json, .n42, .chn).",
    ucmpNeedRun: "No archived simulation run found; click 'Compute Study' first.",
    ucmpOverlayTitle: "Overlay Spectrum (Measured vs Scaled Simulation)",
    ucmpResidTitle: "Residual Plot: (Measured − Simulation) / σ [σ]",
    ucmpSynthBanner: "⚠ SYNTHETIC EXAMPLE DATA — NOT A MEASUREMENT: This file is marked as synthetic example data; it is not a real measurement and is not labelled as independent validation.",
    ucmpGateClosed: "⛔ Comparison gate closed — missing or invalid setup fields:",
    ucmpSplitIndep: "✓ Independent validation: This file does not overlap calibration data and is not synthetic.",
    ucmpSplitCalib: "ℹ Dataset role: Recorded as calibration; SHA-256 tracked for leakage checks.",
    ucmpSplitLeak: "⚠ DATA LEAKAGE DETECTED (not independent validation):",
    ucmpSplitValNote: "ℹ Dataset role: Validation — independent validation label withheld due to synthetic data or warning.",
    ucmpMetricChi2: "Goodness of Fit (χ²/ndf)",
    ucmpMetricPeak: "Peak Diff (Δμ = Meas − Sim; same sign as residual)",
    ucmpMetricFwhm: "FWHM Diff (ΔFWHM = Meas − Sim)",
    ucmpMetricAudit: "Dataset Role & Scale",
    ucmpAxisCounts: "Counts [cnt]",
    ucmpAxisLogCounts: "log₁₀(Counts+1)",
    ucmpAxisPull: "Pull (Meas−Sim)/σ [σ]",
    ucmpEmptyOverlay: "Upload a measurement file and press ▶ Compare Measurement",
    ucmpEmptyResid: "Pull residuals (O−E)/σ will appear here after comparison",
    ucmpLblUserCompare: "Measurement Compare",
    ucmpDone: "Comparison complete",
    ucmpBtnExportJson: "⬇ Report JSON",
    ucmpBtnExportHtml: "⬇ Report HTML",
    ucmpExportNeedCompare: "Run a comparison first before exporting a report.",
    ucmpExportedJson: "Comparison report downloaded as JSON",
    ucmpExportedHtml: "Comparison report downloaded as HTML",
    ucmpLblReportExport: "Report Export",
    uqMcaTitle: "Uncertainty Budget (Energy FWHM)",
    uqBtnOpenDetail: "Detailed Budget (Opt & UQ) →",
    uqBudgetTitle: "Uncertainty Budget",
    uqExpNote: "Experimental uncertainty propagation (Sobol/MC): inputs without a stated source are automatically labelled \"assumption\"; results are not yet validated against lab measurements.",
    uqBtnSync: "⇄ Sync Active Run",
    uqBtnReset: "Defaults",
    uqBtnRun: "▶ Compute Uncertainty Budget",
    uqBtnRunning: "⏳ Computing…",
    uqLblObs: "Observable",
    uqObsFwhm: "Energy FWHM [%]",
    uqObsLce: "LCE — Light Collection [%]",
    uqObsCtr: "CTR — Timing Resolution [ps]",
    uqObsEff: "Detection Efficiency [%]",
    uqLblSampling: "Sampling",
    uqLblSamples: "Samples (N)",
    uqLblStatCounts: "Stat. Counts",
    uqLblRho: "Corr. ρ",
    uqStatusIdle: "Adjust observable and input uncertainties, then press Compute.",
    uqColParam: "Input Parameter",
    uqColNominal: "Nominal",
    uqColUnc: "± Uncertainty",
    uqColDist: "Distribution",
    uqColSource: "Uncertainty Source",
    uqDistNormal: "Normal (1σ)",
    uqDistUniform: "Uniform (±a)",
    uqDistTriangular: "Triangular (±a)",
    uqSrcDatasheet: "datasheet",
    uqSrcUser: "user",
    uqSrcAssumption: "assumption",
    uqSrcUnspecified: "unspecified (→ assumption)",
    uqSrcStat: "statistical",
    uqAutoTag: "auto",
    uqChartTitle: "Uncertainty Contribution Bar Chart (Share of Total Variance [%])",
    uqBreakdownTitle: "Contributor Ranking & Source Labels (Sobol)",
    uqColContrib: "Contributor",
    uqColSourceShort: "Source",
    uqColShare: "Share [%]",
    uqAxisShare: "Share of Total Variance [%]",
    uqAxisContrib: "Contributor",
    uqKpiResult: "Value ± Total Uncertainty (1σ)",
    uqKpiCi: "Confidence Intervals (68% / 95%)",
    uqKpiDecomp: "Statistical vs Parameter Split",
    uqKpiDominant: "Dominant Contributor & Sources",
    uqStatLabel: "Statistical (finite counts)",
    uqNoneLabel: "None",
    uqEmptyChart: "Press ▶ Compute Uncertainty Budget to plot contribution bars",
    uqEmptyTable: "No uncertainty budget computed yet.",
    uqDone: "Uncertainty budget computed",
    uqLblBudget: "Uncertainty Budget",
    uqBannerAssumed: "⚠ Provenance audit: {assumed} input(s) labelled \"assumption\" ({unspec} auto-assigned because no source was specified).",
    uqBannerVerified: "✓ Provenance audit: All input uncertainties are tagged as datasheet or user sources (no assumptions).",
    uqMcaNoteFmt: "95% CI: [{lo}, {hi}] % · Dominant: {dom} · Assumption inputs: {assumed} (auto: {unspec})",
    uqSyncedFromRun: "Synced nominal values from active run.",
    uqNoRunToSync: "No active run or fit to sync from; nothing computed. Tick the demo checkbox to use demo inputs.",
    uqLblDemoMode: "Demo inputs (not a measurement)",
    uqBtnDemoPreset: "Demo Inputs",
    uqBtnExportJson: "⬇ JSON",
    uqBtnExportPng: "⬇ PNG",
    uqDemoTag: "demo input, not a measurement",
    uqDemoBanner: "⚠ DEMO INPUT, NOT A MEASUREMENT: this result was computed from example values and does not represent a measurement or an active run.",
    uqNoSource: "Nothing computed: no active run/fit. Create a run and press 'Sync Active Run', or explicitly choose demo inputs.",
    uqErrNominal: "Invalid nominal ({name}): must be finite and >= 0.",
    uqErrUnc: "Invalid uncertainty ({name}): must be finite and >= 0.",
    uqErrRho: "Invalid correlation rho: must be within 0 to 0.95.",
    uqErrNoRows: "Input table is empty.",
    uqEmptyParams: "No inputs: use Sync Active Run or Demo Inputs.",
    uqSyncNoGain: "Sensor gain missing in catalog; not synced.",
    ucmpBiasWarnUnit: "Bias voltage unit could not be read from the project (expected V / kV / mV); field left empty, enter it manually in Volts.",
    ucmpTempWarnUnit: "Temperature unit could not be read from the project (K vs °C ambiguous); field left empty, enter it manually.",
    ucmpTempWarnRange: "Project temperature is outside 200-400 K ({k} K); rejected, field left empty.",
    ucmpTempWarnMissing: "No T_op in project; temperature left empty.",
    ucmpSetupWarnMissing: "Missing setup fields left empty: {fields}. The gate stays closed until they are filled.",
    uqP_photopeak_mv: "Photopeak centroid",
    uqP_baseline_noise_rms_mv: "Baseline noise (RMS)",
    uqP_mean_charge_pc: "Mean pulse charge",
    uqP_sensor_gain: "Sensor gain",
    uqP_excess_noise_factor: "Excess noise factor (ENF)",
    uqP_r_intrinsic_pct: "Intrinsic resolution (R_intr)",
    uqP_reflectivity: "Wrap reflectivity",
    uqP_coupling_eff: "Optical coupling eff.",
    uqP_area_fraction: "Sensor area fraction",
    uqP_length_mm: "Crystal length",
    uqP_atten_length_mm: "Optical atten. length",
    uqP_n_pe: "Photoelectrons (N_pe)",
    uqP_tau_rise_ns: "Rise time (τ_rise)",
    uqP_tau_decay_ns: "Decay time (τ_decay)",
    uqP_sptr_ps: "Single-photon SPTR",
    uqP_elec_jitter_ps: "Electronics jitter",
    uqP_geom_eff: "Geometric efficiency",
    uqP_mu_per_cm: "Attenuation coeff. (μ)",
    uqP_thickness_cm: "Detector thickness",
    uqP_photofraction: "Photofraction",
    uqP_live_fraction: "Live-time fraction",
    valStTitle: "Validation Status (Recorded Benchmark Checks)",
    valStReadOnly: "read-only JSON",
    valStBtnRefresh: "↻ Refresh",
    valStNote: "Read-only view from recorded validation JSON files in the repository. FAIL, NOT_EVALUATED, and unreadable records are never hidden and appear at the top by default. Calibration data and independent validation are separated; no overall pass percentage is shown.",
    valStSplitAll: "All",
    valStSplitIndep: "Independent test",
    valStSplitCalib: "Calibration data",
    valStSplitCode: "Code / analytic",
    valStSplitMixed: "Calib + holdout (mixed)",
    valStColName: "Model / Benchmark",
    valStColVerdict: "Status",
    valStColSplit: "Data Role",
    valStColBlind: "Blindness",
    valStColDoi: "Source DOI",
    valStColCriterion: "Criterion",
    valStColResult: "Result",
    valStLoading: "Loading validation records…",
    valStLoadErr: "Validation JSON records could not be read",
    valStUnreadable: "unreadable",
    valStUnreadableWarn: "⚠ {n} validation JSON file(s) missing or corrupt (unreadable); none counted as PASS.",
    valStBlindYes: "Blind (pre-registered)",
    valStBlindMixed: "Blind (FAIL) + post-hoc",
    valStBlindNo: "Not blind (post-hoc)",
    valStBlindUnknown: "Not stated",
    valStSumFail: "FAIL",
    valStSumNotEval: "NOT_EVALUATED",
    valStSumUnreadable: "Unreadable",
    valStSumPass: "PASS",
    valStSumTotal: "Records",
    valStSumIndep: "Independent",
    valStSumCalib: "Calibration",
    valStSumMixed: "Mixed",
    valStSumCode: "Code/Analytic",
    valStNoDoi: "No DOI",
    valStEmptyFilter: "No entries match this data-role filter.",
    btnThemeDark: "☾ Dark",
    btnThemeLight: "☀ Light",
    ttlThemeToggle: "Toggle light / dark theme",
    btnHelpMenu: "? Help ▾",
    ttlHelpMenu: "Help and quick start tour",
    popHelpTitle: "Help & Shortcuts",
    btnStartTour: "🧭 Open Guided Tour",
    btnHelpQuickSearch: "🔎 Search Tabs (Ctrl+K)",
    catBasic: "Basic (6)",
    ttlCatBasic: "Core workspace tabs",
    btnTabSearch: "🔎 Ctrl+K",
    ttlTabSearch: "Search and jump to tab (Ctrl+K)",
    lblRecentTabs: "Recent:",
    tabSearchTitle: "Jump to Tab (Ctrl+K)",
    phTabSearch: "Type a tab name, category, or key (e.g. MCA, PCB, calib)...",
    tabSearchHint: "↑/↓ to select · Enter to jump · Esc to close",
    tabSearchRecent: "recent",
    tabSearchNoMatch: "No matching tabs found.",
    btnTourSkip: "Skip",
    btnTourPrev: "← Back",
    btnTourNext: "Next →",
    btnTourDone: "Done ✓",
    tourStep1Title: "1. Pick a Project or Example",
    tourStep1Body: "Open a detector setup from the Project or Gallery menu in the top bar, or drag and drop your own file.",
    tourStep2Title: "2. Model Tree & Settings",
    tourStep2Body: "Use the left Model Builder tree to inspect and edit geometry, scintillator, source, sensor, and electronics parameters.",
    tourStep3Title: "3. Compute the Study",
    tourStep3Body: "Click Compute Study to update radiation transport, SPICE pulse response, and the MCA spectrum in one step.",
    tourStep4Title: "4. Basic / All Tabs & Ctrl+K",
    tourStep4Body: "Basic view keeps the 6 core tabs up front; All (22) shows every tab, recent tabs stay on top, and Ctrl+K jumps to any tab.",
    tourStep5Title: "5. Theme, Language & Help",
    tourStep5Body: "Switch TR/EN language or light/dark theme in the top-right bar, and reopen this tour anytime from the Help menu.",
    cfStripLabel: "Flow",
    cfStepDetector: "Detector",
    cfStepPreamp: "Preamplifier",
    cfStepBoard: "Board",
    cfStepResult: "Result",
    cfStaleBadge: "Stale",
    cfStripIdle: "Single detector-to-board flow",
    cfStripRunning: "Computing chain…",
    cfStripStaleBoard: "Board changed · Result is stale",
    cfStripStaleInputs: "Inputs changed · Result is stale",
    cfStripDoneBoard: "{net}: CTR {bare} → {board} ps · t_r {rise} ns",
    cfStripDoneBare: "Bare CTR {ctr} ps · t_r {rise} ns",
    cfStripDoneGeneric: "Chain computed",
    cfBtnRun: "▶ Compute",
    cfBtnRunning: "⏳ Computing…",
    cfBtnRefresh: "↻ Refresh",
    cfBtnRecompute: "↻ Recompute",
    cfBtnRefreshNow: "↻ Refresh Now",
    cfBtnRefreshResult: "↻ Refresh Result",
    cfBtnToResult: "Go to Result →",
    cfBtnRunToResult: "▶ Compute & View Result",
    cfBtnCloseTtl: "Close flow view",
    cfBoardSrcPulse: "Pulse ← Step 2 (Preamplifier)",
    cfBoardDocLoading: "Board ← PCB Editor",
    cfBoardDocInfo: "Board ← PCB Editor: {name} ({parts} parts, {tracks} tracks)",
    cfBoardDocNotLoaded: "Board ← PCB Editor (not loaded yet)",
    cfLblInputNet: "Input net",
    cfLblIncludeBoard: "Include board",
    cfBoardStaleMsg: "Board changed · Result is stale",
    cfDetTitle: "1 · Detector (Crystal + SiPM + Coupling)",
    cfDetSrcDefault: "Input source: Active project (.dfproj.json) and component catalog (df-catalog)",
    cfDetSrcNamed: "Input source: Active project ({project}) and component catalog (df-catalog)",
    cfNoProjectName: "no project",
    cfBtnSyncProj: "⇄ Sync Active Project",
    cfBtnOpenDetSettings: "Open in Model Tree",
    cfBtnNextPreamp: "Preamplifier →",
    cfCardCrystal: "Scintillator Crystal",
    cfCardSensor: "SiPM Sensor",
    cfCardCoupling: "Coupling & Source",
    cfSrcProj: "Project",
    cfSrcCatalog: "Catalog",
    cfSrcCustom: "Flow override",
    cfSrcDefault: "Has defaults",
    cfNoteDefaults: "Fields missing from the project were filled with defaults, please check: {fields}.",
    cfNoteEventsClamped: "The project's event count ({project}) is outside this chain's limit; {used} is used.",
    cfSrcStep1: "Step 1 → 2",
    cfLblCrystal: "Component",
    cfLblSensor: "Component (SiPM)",
    cfLblBias: "Bias V_bias (V)",
    cfLblTemp: "Temperature T (K)",
    cfLblLce: "Optical collection eff. (0–1)",
    cfLblEnergy: "Energy (keV)",
    cfLblEvents: "Events",
    cfCatRefPrefix: "Catalog",
    cfOpticNotMeasuredNote: "Optical transit time is NOT MEASURED in this chain.",
    cfNoteBoxApproximation: "The active project uses a non-box crystal; this endpoint takes box dimensions (X×Y×Z).",
    cfNoteSipmRequired: "The active project sensor ({projSensor}) is not a SiPM; selected {picked} from catalog for this chain.",
    cfPreTitle: "2 · Preamplifier (Behavioral TIA)",
    cfPreSrcLine: "Input: Step 1 (Detector single-cell charge, df-engine-lod0) + Active project electronics → df-spice-chain",
    cfBtnPrevDet: "← Detector",
    cfBtnOpenElec: "Electronics Settings",
    cfBtnNextBoard: "Board (PCB) →",
    cfCardPreamp: "TIA Parameters",
    cfPreNoiseNote: "Thermal noise comes from the feedback resistor (df-engine-lod0 4_electronics); amplifier voltage noise and the board's effect on noise are NOT MEASURED.",
    cfCardUpstreamDet: "Inputs from Step 1",
    cfUpChargeOrigin: "Single-cell charge",
    cfUpChargeEngine: "df-engine-lod0 (3_sensor: SiPM gain × e)",
    cfResTitle: "4 · Result — Without Board vs With Board",
    cfResProvIdle: "Input: Step 1 (Detector) → Step 2 (Preamplifier) → Step 3 (Board) → chain engine",
    cfResProvFilled: "Input: {crystal} → {sensor} → {preamp} → {board}",
    cfProvNoBoard: "No board (detector + preamplifier only)",
    cfBtnBackBoard: "← Edit Board",
    cfResStaleMsg: "Flow inputs changed — the displayed result is stale.",
    cfResStaleBoardMsg: "A trace or part changed on the board — the displayed result is stale.",
    cfResEmpty: "Not computed yet. Click ▶ Compute to run the detector, preamplifier and board flow.",
    cfTblTimingTitle: "Timing & Pulse — Without Board vs With Board Side by Side",
    cfColMetric: "Quantity",
    cfColBare: "Without Board",
    cfColBoard: "With Board",
    cfColDiff: "Difference (With − Without)",
    cfColOrigin: "Source / Engine",
    cfUncFootNote: "± values are MC counting statistical uncertainty only (distribution-free jackknife 1σ on CTR = √2·2.3548·σ from the 5σ-clipped sample SD); difference uncertainty is independent quadrature (upper bound under shared seed). See the blind-test warning beside this table for systematic model bias.",
    cfRowCtrLe: "CTR — Leading Edge (FWHM)",
    cfRowCtrCfd: "CTR — Constant Fraction (CFD FWHM)",
    cfRowThreshold: "Leading-Edge Threshold",
    cfRowRiseTime: "10–90% Rise Time",
    cfRowBoardDelay: "Board Delay (50% Edge)",
    cfRowPeak: "Single-Cell Peak",
    cfRowCharge: "Single-Cell Charge",
    cfRowNoise: "Baseline Noise (RMS)",
    cfNoiseBoardNotMeas: "board effect: NOT MEASURED",
    cfNotMeasured: "NOT MEASURED",
    cfRingingWarn: "⚠ Ringing makes the edge steeper: rise time with board ({board} ns) is shorter than without ({bare} ns). This is not counted as a timing gain; timing keeps its value without the board, board effect is NOT MEASURED.",
    cfPulsePlotTitle: "Single-Cell Pulse: Without Board vs With Board",
    cfLgBare: "Without Board",
    cfLgBoard: "With Board",
    cfBoardParTitle: "Board Input Net Parasitics",
    cfNoBoardSelected: "Board excluded; only detector + preamplifier were evaluated.",
    cfParLength: "Trace length",
    cfParL: "Series inductance (L)",
    cfParC: "Net capacitance (C_net)",
    cfParR: "Series resistance (R)",
    cfParCSipm: "SiPM terminal cap. (C_SiPM)",
    cfParDamping: "Damping ratio (ζ)",
    cfWarnTitle: "⚠ Blind Test Warning",
    cfWarnFallback: "Blind-test status is loaded from the server when the chain is computed; no test outcome is assumed before results arrive.",
    cfNotesTitle: "Model Notes",
    cfErrInvalidFields: "Invalid or missing flow input: {fields}",
    cfErrRequest: "Chain computation error",
  },
};

const _memStorage = new Map();
function safeStorageGet(key) {
  try {
    return window.localStorage.getItem(key);
  } catch (_) {
    return _memStorage.has(key) ? _memStorage.get(key) : null;
  }
}
function safeStorageSet(key, value) {
  _memStorage.set(key, String(value));
  try {
    window.localStorage.setItem(key, String(value));
  } catch (_) {
    /* ignore storage restrictions in embedded previews or blocked storage */
  }
}

const _dfUrlParams = new URLSearchParams(window.location.search);
const _dfUrlLang = _dfUrlParams.get("lang");
function detectInitialLang() {
  if (_dfUrlLang === "tr" || _dfUrlLang === "en") return _dfUrlLang;
  const saved = safeStorageGet("df_studio_lang");
  if (saved === "tr" || saved === "en") return saved;
  const nav = typeof navigator !== "undefined" && navigator.language ? String(navigator.language).toLowerCase() : "";
  return nav.startsWith("tr") ? "tr" : "en";
}
let currentLang = detectInitialLang();
const t = (key) => (I18N[currentLang] && I18N[currentLang][key]) || I18N.en[key] || key;
/** Translated text with `{name}` placeholders filled from `vars`; shared with fem.js / analysis.js. */
const tf = (key, vars = {}) => t(key).replace(/\{(\w+)\}/g, (m, k) => (k in vars ? String(vars[k]) : m));
window.dfT = tf;
window.dfGetActivePcbParams = () => {
  const rf = Number(project?.parameters?.R_f?.expr);
  const bw = Number(project?.parameters?.BW_tia?.expr);
  const qRun = Number(lastRun?.analysis?.mean_charge_pc);
  const qParam = Number(project?.parameters?.Q_pulse_pC?.expr);
  const q = Number.isFinite(qRun) && qRun >= 0.1 && qRun <= 1000
    ? Number(qRun.toFixed(2))
    : (Number.isFinite(qParam) && qParam >= 0.1 && qParam <= 1000 ? qParam : null);
  return {
    feedback_r_ohm: Number.isFinite(rf) && rf >= 10 && rf <= 1e6 ? rf : null,
    bandwidth_mhz: Number.isFinite(bw) && bw >= 1 && bw <= 5000 ? bw : null,
    charge_pc: q,
    project_name: project?.name || "",
  };
};
window.dfRegisterExportedField = (relPath, material) => {
  if (!relPath) return;
  if (appState && Array.isArray(appState.sample_field_files)) {
    if (!appState.sample_field_files.includes(relPath)) {
      appState.sample_field_files.unshift(relPath);
    }
  }
  const mat = material || fieldFileMaterial(relPath) || "czt";
  if ($("selFieldMat")) $("selFieldMat").value = mat;
  if ($("selSemiMat")) $("selSemiMat").value = mat;
  populateFieldSelector(relPath);
  if ($("selFieldFile")) $("selFieldFile").value = relPath;
  if ($("selSemiField")) $("selSemiField").value = relPath;
  document.querySelector('.tab[data-tab="field"]')?.click();
  setTimeout(() => runFieldSim(false), 50);
};

let appState = null;
let project = null;
let lastRun = null;
let runHistory = [];
let selectedHistoryIds = new Set();
const HISTORY_COLORS = ['#10b981', '#fb7185', '#a78bfa', '#facc15', '#38bdf8'];
let lastField = null;
let lastSweep = null;
let lastSweep2d = null;
let lastCoinc = null;
let lastChain = null;
let lastEngines = null;
let lastSemiMca = null;
let lastCalibFit = null;
let lastValidationStatus = null;
let valStatusSplitFilter = "all";
let ucmpSelectedFile = null; // { name, isBinary, text, base64, size }
let lastUserCompare = null;
let ucmpLogScale = false;
let ucmpPlotGeom = null;
let lastOptics = null;
let lastOpticsCompare = null;
let lastDaq = null;
let lastOptuq = null;
let lastCalibPoints = [];
let baselineRunBeforeCalib = null;
let lastRootInspect = null;
let lastBudget = null;
let lastBudgetRunKey = null;
let lastUqBudget = null;
let uqBudgetBarGeom = null;
let uqBudgetInFlight = false;
let uqBudgetPending = false;
let uqBudgetPendingSync = false;
let uqBudgetPendingForceSync = false;
let lastExpCompare = null;
let lastHwBridge = null;
let storedBackgroundMca = null;
let lastSpecAnalyze = null;
let solid3dMode = true;
let mcaLogScale = false;
let mcaKevMode = false;
let tofLogScale = false;
let filePreviewState = null;
let selectedNode = "parameters";
const cadMeshCache = new Map();

const cam = { yaw: -0.62, pitch: 0.36, zoom: 1.0, dragging: false, lastX: 0, lastY: 0 };

function getTreeSections() {
  return [
    { group: t("grpGlobal"), items: [{ id: "parameters", label: t("nodeParams"), tag: "SI" }] },
    {
      group: t("grpComp"),
      items: [
        { id: "geometry", label: t("nodeGeo"), tag: "3D/.stl" },
        { id: "scintillator", label: t("nodeScint"), tag: "G4" },
        { id: "source", label: t("nodeSource"), tag: "Beam" },
        { id: "sensor", label: t("nodeSensor"), tag: "Vendor" },
        { id: "electronics", label: t("nodeElec"), tag: ".cir" },
      ],
    },
    {
      group: t("grpSemi"),
      items: [{ id: "field", label: t("nodeField"), tag: "FEM" }],
    },
    {
      group: t("grpStudy"),
      items: [
        { id: "study", label: t("nodeStudy"), tag: "LOD" },
        { id: "catalog", label: t("nodeCatalog"), tag: "DB" },
        { id: "files", label: t("nodeFiles"), tag: "ANY" },
      ],
    },
  ];
}

function applyLanguage(lang) {
  currentLang = lang === "en" ? "en" : "tr";
  safeStorageSet("df_studio_lang", currentLang);
  document.documentElement.lang = currentLang;
  $("btnLangTr")?.classList.toggle("active", currentLang === "tr");
  $("btnLangEn")?.classList.toggle("active", currentLang === "en");

  document.querySelectorAll("[data-i18n]").forEach((el) => {
    el.innerHTML = t(el.getAttribute("data-i18n"));
  });
  // initial text of elements the app rewrites later: translated only while still unchanged
  document.querySelectorAll("[data-i18n-init]").forEach((el) => {
    const key = el.getAttribute("data-i18n-init");
    const plain = (v) => String(v ?? "").replace(/<[^>]*>/g, "").trim();
    const untouched =
      el.dataset.i18nShown === undefined
        ? [I18N.tr[key], I18N.en[key]].some((v) => plain(v) === el.textContent.trim())
        : el.innerHTML === el.dataset.i18nShown;
    if (!untouched) return;
    el.innerHTML = t(key);
    el.dataset.i18nShown = el.innerHTML;
  });
  document.querySelectorAll("[data-i18n-title]").forEach((el) => {
    el.title = t(el.getAttribute("data-i18n-title"));
  });
  if (typeof renderGallerySelector === "function") renderGallerySelector();
  const selRec = $("selRecent");
  if (selRec && selRec.options.length > 0 && selRec.options[0].value === "") {
    selRec.options[0].textContent = currentLang === "tr" ? "Son projeler…" : "Recent projects…";
  }
  if (typeof lastEngines !== "undefined" && lastEngines) {
    renderEngineMatrix();
    renderEnginesPopover();
  }
  document.querySelectorAll("[data-i18n-placeholder]").forEach((el) => {
    el.placeholder = t(el.getAttribute("data-i18n-placeholder"));
  });
  // fem.js / analysis.js re-render their generated text
  document.dispatchEvent(new CustomEvent("detforge:lang", { detail: currentLang }));

  const adv = $("advisoryBar");
  if (adv && [I18N.tr.readyMsg, I18N.en.readyMsg, "DetForge Studio"].includes(adv.textContent.trim())) {
    adv.innerHTML = t("readyMsg");
  }
  if (lastPhysicsDiagnostics) renderPhysicsDiagnostics(lastPhysicsDiagnostics);

  renderTree();
  renderInspector();
  populateSweepParams();
  syncCoincModeVisibility();
  if (lastRun) renderRunResults();
  if (lastField) renderFieldResults();
  if (lastCoinc) renderCoincMetrics();
  if (lastHwBridge) renderHwMetrics();
  if (lastDaq) renderDaqSummary();
  if (lastOptuq) renderOptuqSummary();
  if (lastRadiation) renderRadiationSummary();
  if (lastNeutron) renderNeutronSummary();
  syncNeutronMode();
  if (typeof syncImagingMode === "function") syncImagingMode();
  if (lastSpectro) {
    renderSpectroSummary();
    renderSpectroPeaksTable();
    renderSpectroMdaTable();
  }
  updateSpectroScaleButton();
  if (typeof renderUserCompareResults === "function" && lastUserCompare) {
    renderUserCompareResults();
  }
  if ($("ucmpFileInfo") && !ucmpSelectedFile) {
    $("ucmpFileInfo").textContent = t("ucmpNoFile");
  }
  if (typeof refreshUqBudgetLabels === "function") {
    refreshUqBudgetLabels();
  }
  if (typeof renderValidationStatus === "function" && lastValidationStatus) {
    renderValidationStatus();
  }
  updateThemeButton();
  renderTourStep();
  renderRecentTabsBar();
  renderTabSearchList($("inpTabSearch")?.value || "");
  drawAllPlots();
}

function escapeHtml(text) {
  return String(text).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
}

/** Error from the shared server error body {ok, kind, error, issues}; keeps invalid-field issues. */
function apiError(data, fallback) {
  const err = new Error(data.error || fallback);
  err.kind = data.kind || "failed";
  if (data.kind === "invalid" && Array.isArray(data.issues)) err.issues = data.issues;
  return err;
}

function showRunError(err) {
  if (!err.issues || !err.issues.length) {
    const tag = err.kind ? ` [${escapeHtml(err.kind)}]` : "";
    setAdvisory(`${t("errWord")}${tag}: ${escapeHtml(err.message)}`, "err-text");
    return;
  }
  const items = err.issues
    .map((i) => `<span class="issue"><code>${escapeHtml(i.path)}</code> ${escapeHtml(i.message)}</span>`)
    .join(" · ");
  setAdvisory(`${tf("msgInvalidProject", { n: err.issues.length })}: ${items}`, "err-text");
}

function setAdvisory(text, cls = "") {
  const bar = $("advisoryBar");
  bar.className = "advisory-bar " + cls;
  bar.innerHTML = text;
}

function drawAllPlots() {
  const rep = lastRun?.report;
  const smEl = $("shieldMetrics");
  if (smEl) {
    const sh = rep?.shielding;
    if (sh && Array.isArray(sh.layers) && sh.layers.length > 0) {
      smEl.classList.remove("hidden");
      const l0 = sh.layers[0];
      const totalMfp = sh.layers.reduce((acc, l) => acc + l.mean_free_paths, 0);
      const stackSummary = sh.layers.map((l) => `${l.material} ${l.thickness_mm.toFixed(1)}mm`).join(" + ");
      const bFactor = sh.build_up_factor ?? rep?.build_up_factor ?? null;
      const g4ObsTx = sh.observed_g4_transmission;
      const fluoCnt = sh.fluorescence_events;
      const buildupCard = bFactor != null
        ? `<div class="metric-card"><span>${t("metricShieldBuildup")}</span><strong>B = ${bFactor.toFixed(3)}</strong><small>G4: ${((g4ObsTx ?? 0) * 100).toFixed(2)}% / XCOM: ${(sh.weighted_transmission * 100).toFixed(2)}%${fluoCnt != null ? ` · Fluo: ${fluoCnt}` : ""}</small></div>`
        : "";
      smEl.innerHTML = `
        <div class="metric-card"><span>${t("metricShieldTx")}</span><strong>${(sh.total_transmission * 100).toFixed(2)}%</strong><small>@ ${sh.energy_kev.toFixed(1)} keV · Weighted: ${(sh.weighted_transmission * 100).toFixed(2)}%</small></div>
        ${buildupCard}
        <div class="metric-card"><span>${t("metricShieldHvl")}</span><strong>${l0.hvl_mm.toFixed(2)} / ${l0.tvl_mm.toFixed(1)} mm</strong><small>${l0.material} μ=${l0.mu_per_cm.toFixed(3)} cm⁻¹</small></div>
        <div class="metric-card"><span>${t("metricShieldStack")}</span><strong>${sh.total_thickness_mm.toFixed(1)} mm</strong><small>${stackSummary} · ${sh.areal_density_g_cm2.toFixed(2)} g/cm²</small></div>
        <div class="metric-card"><span>${t("metricShieldMfp")}</span><strong>${totalMfp.toFixed(2)} λ</strong><small>${bFactor != null ? "Geant4 3D + NIST XCOM" : (sh.photon_attenuation_applied ? "NIST XCOM Narrow-Beam" : "Non-photon (unattenuated)")}</small></div>
      `;
    } else {
      smEl.classList.add("hidden");
      smEl.innerHTML = "";
    }
  }
  if (rep?.diagnostics) {
    renderPhysicsDiagnostics(rep.diagnostics);
  }
  draw3D();
  drawSpicePlot();
  drawMcaPlot();
  drawDeadTimePlot();
  updateResolutionBudget();
  drawFieldPlots();
  drawSweepPlot();
  drawSweep2dPlots();
  drawCoincPlots();
  drawChainPlots();
  drawSemiMcaPlots();
  drawCalibPlots();
  drawUserComparePlots();
  drawHwBridgePlots();
  drawOpticsPlots();
  if (lastOptics?.tracks?.length) kickOpticsTracks(false);
  else drawOpticsTracks();
  drawDaqPlots();
  drawImagingView();
  drawImagingProfiles();
  drawRadiationPlots();
  drawNeutronPlots();
  drawSpectroPlots();
  drawUqBudgetBarChart();
  drawOptuqPlots();
  drawHwLivePlot();
  redrawLabScan();
  renderFeatureTree();
}

function redrawLabScan() {
  if (lastLabScanReport) drawLabScanPlot(lastLabScanReport);
  else drawLabScanPlaceholder();
}

// Size changes that fire no window `resize` (enlarged panel, collapsed sidebar, tab switch) must also redraw,
// otherwise the old bitmap is stretched by CSS. One observer per canvas redraws only that canvas.
function watchCanvasSize() {
  if (typeof ResizeObserver === "undefined") return;
  const draws = {
    canvasLabScan: redrawLabScan,
    canvasHwCompare: drawHwBridgePlots,
    canvasHwResid: drawHwBridgePlots,
    canvasHwWave: drawHwBridgePlots,
    canvasHwLive: drawHwLivePlot,
    canvasOptuqConv: drawOptuqPlots,
    canvasOptuqDist: drawOptuqPlots,
  };
  const pending = new Set();
  const flush = () => {
    const fns = new Set(pending);
    pending.clear();
    fns.forEach((f) => f());
  };
  const ro = new ResizeObserver((entries) => {
    let any = false;
    for (const e of entries) {
      const f = draws[e.target.id];
      // Hidden tabs report 0x0; they redraw when shown (activateTab).
      if (f && e.contentRect.width > 0) { pending.add(f); any = true; }
    }
    if (any) requestAnimationFrame(flush);
  });
  Object.keys(draws).forEach((id) => { const c = $(id); if (c) ro.observe(c); });
}

const BASIC_TABS = ["3d", "spice", "mca", "sweep", "calib", "history"];
const TAB_CATEGORIES = {
  basic: BASIC_TABS,
  geo: ["3d", "optics", "field", "fem"],
  elec: ["spice", "chain", "daq", "hw", "pcb"],
  spec: ["mca", "spectro", "coinc"],
  adv: ["imaging", "radiation", "neutron", "suite"],
  study: ["sweep", "optuq", "calib"],
  tools: ["analysis", "history", "assistant"],
};
const TAB_CATEGORY_KEYS = {
  geo: "catGeo",
  elec: "catElec",
  spec: "catSpec",
  adv: "catAdv",
  study: "catStudy",
  tools: "catTools",
};
let activeCategory = "basic";

const RECENT_TABS_KEY = "df_studio_recent_tabs";
const RECENT_TABS_MAX = 6;
let recentTabs = [];

const THEME_STORAGE_KEY = "df_studio_theme";
let currentTheme = "light";

const TOUR_DONE_KEY = "df_studio_tour_done";
const TOUR_STEPS = [
  { target: "#selProject", titleKey: "tourStep1Title", bodyKey: "tourStep1Body" },
  { target: "#modelTree", titleKey: "tourStep2Title", bodyKey: "tourStep2Body" },
  { target: "#btnRun", titleKey: "tourStep3Title", bodyKey: "tourStep3Body" },
  { target: ".cat-ribbon", titleKey: "tourStep4Title", bodyKey: "tourStep4Body" },
  { target: "#btnThemeToggle", titleKey: "tourStep5Title", bodyKey: "tourStep5Body" },
];
let tourIndex = 0;
let tourOpen = false;
let tourHighlightedEl = null;

let tabSearchSelIdx = 0;
let tabSearchMatches = [];

function detectInitialTheme() {
  const urlTheme = _dfUrlParams.get("theme");
  if (urlTheme === "dark" || urlTheme === "light") return urlTheme;
  const saved = safeStorageGet(THEME_STORAGE_KEY);
  if (saved === "dark" || saved === "light") return saved;
  return "light";
}

function updateThemeButton() {
  const btn = $("btnThemeToggle");
  if (!btn) return;
  const isDark = currentTheme === "dark";
  btn.textContent = isDark ? t("btnThemeLight") : t("btnThemeDark");
  btn.setAttribute("aria-pressed", isDark ? "true" : "false");
  btn.title = t("ttlThemeToggle");
}

function applyTheme(theme, persist = true) {
  currentTheme = theme === "dark" ? "dark" : "light";
  if (currentTheme === "dark") {
    document.documentElement.dataset.theme = "dark";
  } else {
    delete document.documentElement.dataset.theme;
  }
  if (persist) safeStorageSet(THEME_STORAGE_KEY, currentTheme);
  updateThemeButton();
}

function toggleTheme() {
  applyTheme(currentTheme === "dark" ? "light" : "dark", true);
}

function clearTourHighlight() {
  if (tourHighlightedEl) {
    tourHighlightedEl.classList.remove("df-tour-target");
    tourHighlightedEl = null;
  }
}

function renderTourStep() {
  const step = TOUR_STEPS[Math.max(0, Math.min(TOUR_STEPS.length - 1, tourIndex))];
  if (!step) return;
  const badge = $("tourStepBadge");
  const title = $("tourStepTitle");
  const body = $("tourStepBody");
  const prev = $("btnTourPrev");
  const next = $("btnTourNext");
  if (badge) badge.textContent = `${tourIndex + 1} / ${TOUR_STEPS.length}`;
  if (title) title.textContent = t(step.titleKey);
  if (body) body.textContent = t(step.bodyKey);
  if (prev) prev.disabled = tourIndex <= 0;
  if (next) next.textContent = tourIndex >= TOUR_STEPS.length - 1 ? t("btnTourDone") : t("btnTourNext");
  clearTourHighlight();
  if (tourOpen && step.target) {
    const targetEl = document.querySelector(step.target);
    if (targetEl) {
      targetEl.classList.add("df-tour-target");
      tourHighlightedEl = targetEl;
    }
  }
}

function startTour(stepIdx = 0) {
  tourIndex = Math.max(0, Math.min(TOUR_STEPS.length - 1, Number(stepIdx) || 0));
  tourOpen = true;
  $("tourCard")?.classList.remove("hidden");
  renderTourStep();
}

function closeTour(markDone = true) {
  tourOpen = false;
  $("tourCard")?.classList.add("hidden");
  clearTourHighlight();
  if (markDone) safeStorageSet(TOUR_DONE_KEY, "1");
}

function maybeAutoStartTour() {
  renderTourStep();
  if (_dfUrlParams.get("capture") === "1" || _dfUrlParams.get("tour") === "0") return;
  if (_dfUrlParams.get("tour") === "1" || safeStorageGet(TOUR_DONE_KEY) !== "1") {
    startTour(0);
  }
}

function loadRecentTabs() {
  const valid = new Set(Array.from(document.querySelectorAll(".tabbar .tab[data-tab]")).map((el) => el.dataset.tab));
  let parsed = [];
  const raw = safeStorageGet(RECENT_TABS_KEY);
  if (raw) {
    try {
      const arr = JSON.parse(raw);
      if (Array.isArray(arr)) parsed = arr.filter((k) => typeof k === "string" && valid.has(k));
    } catch (_) {
      parsed = [];
    }
  }
  const activeTab = document.querySelector(".tabbar .tab.active")?.dataset?.tab || "3d";
  if (!parsed.length && valid.has(activeTab)) parsed = [activeTab];
  recentTabs = parsed.slice(0, RECENT_TABS_MAX);
  applyTabRecentOrder();
  renderRecentTabsBar();
}

function getTabLabel(tabName, langOverride) {
  const btn = document.querySelector(`.tabbar .tab[data-tab="${tabName}"]`);
  if (!btn) return tabName;
  const i18nEl = btn.hasAttribute("data-i18n") ? btn : btn.querySelector("[data-i18n]");
  if (i18nEl) {
    const key = i18nEl.getAttribute("data-i18n");
    if (langOverride && I18N[langOverride]?.[key]) return I18N[langOverride][key];
    return t(key);
  }
  return btn.textContent.trim();
}

function applyTabRecentOrder() {
  const rank = new Map();
  recentTabs.forEach((tabName, idx) => rank.set(tabName, -100 + idx));
  document.querySelectorAll(".tabbar .tab[data-tab]").forEach((tabEl) => {
    const r = rank.get(tabEl.dataset.tab);
    tabEl.style.order = r !== undefined ? String(r) : "0";
  });
}

function renderRecentTabsBar() {
  const bar = $("recentTabsBar");
  const list = $("recentTabsList");
  if (!bar || !list) return;
  if (recentTabs.length <= 1) {
    bar.classList.add("hidden");
    list.innerHTML = "";
    return;
  }
  bar.classList.remove("hidden");
  const cur = document.querySelector(".tabbar .tab.active")?.dataset?.tab || "";
  list.innerHTML = "";
  for (const tabName of recentTabs) {
    const chip = document.createElement("button");
    chip.type = "button";
    chip.className = "recent-tab-chip" + (tabName === cur ? " active" : "");
    chip.dataset.recentTab = tabName;
    chip.textContent = getTabLabel(tabName);
    chip.addEventListener("click", () => jumpToTab(tabName));
    list.appendChild(chip);
  }
}

function recordRecentTab(tabName) {
  if (!tabName) return;
  recentTabs = [tabName, ...recentTabs.filter((x) => x !== tabName)].slice(0, RECENT_TABS_MAX);
  safeStorageSet(RECENT_TABS_KEY, JSON.stringify(recentTabs));
  applyTabRecentOrder();
  renderRecentTabsBar();
}

function categoryOfTab(tabName) {
  for (const cat of ["geo", "elec", "spec", "adv", "study", "tools"]) {
    if ((TAB_CATEGORIES[cat] || []).includes(tabName)) return cat;
  }
  return "geo";
}

function setActiveCategory(cat, openFirst = false) {
  activeCategory = cat;
  document.querySelectorAll(".cat-btn[data-cat]").forEach((b) => {
    b.classList.toggle("active", b.dataset.cat === cat);
  });
  const tabbar = document.querySelector(".tabbar");
  const showAll = cat === "all";
  if (tabbar) tabbar.classList.toggle("tabbar-all", showAll);
  const allowed = showAll ? null : (TAB_CATEGORIES[cat] || []);
  document.querySelectorAll(".tabbar .tab").forEach((tabEl) => {
    const visible = showAll || allowed.includes(tabEl.dataset.tab);
    tabEl.classList.toggle("tab-cat-hidden", !visible);
  });
  applyTabRecentOrder();
  if (openFirst && !showAll && allowed.length) {
    const cur = document.querySelector(".tabbar .tab.active")?.dataset?.tab;
    if (!allowed.includes(cur)) {
      const targetBtn = document.querySelector(`.tabbar .tab[data-tab="${allowed[0]}"]`);
      if (targetBtn) targetBtn.click();
    }
  }
}

function jumpToTab(tabName) {
  const btn = document.querySelector(`.tabbar .tab[data-tab="${tabName}"]`);
  if (!btn) return false;
  if (activeCategory !== "all") {
    const allowed = TAB_CATEGORIES[activeCategory] || [];
    if (!allowed.includes(tabName)) {
      setActiveCategory(categoryOfTab(tabName), false);
    }
  }
  btn.click();
  return true;
}

function getTabSearchEntries(query) {
  const rawQ = String(query || "").trim();
  const qLo = rawQ.toLowerCase();
  const qTr = rawQ.toLocaleLowerCase("tr");
  const recentRank = new Map();
  recentTabs.forEach((tabName, idx) => recentRank.set(tabName, idx));

  const entries = Array.from(document.querySelectorAll(".tabbar .tab[data-tab]")).map((btn, domIdx) => {
    const id = btn.dataset.tab;
    const catKey = categoryOfTab(id);
    const label = getTabLabel(id);
    const labelTr = getTabLabel(id, "tr");
    const labelEn = getTabLabel(id, "en");
    const catLabel = t(TAB_CATEGORY_KEYS[catKey] || "catGeo");
    const catTr = I18N.tr[TAB_CATEGORY_KEYS[catKey] || "catGeo"] || "";
    const catEn = I18N.en[TAB_CATEGORY_KEYS[catKey] || "catGeo"] || "";
    const hay = `${id} ${label} ${labelTr} ${labelEn} ${catKey} ${catLabel} ${catTr} ${catEn}`;
    return {
      id,
      label,
      catLabel,
      domIdx,
      recentIdx: recentRank.has(id) ? recentRank.get(id) : 999,
      isRecent: recentRank.has(id),
      hayLo: hay.toLowerCase(),
      hayTr: hay.toLocaleLowerCase("tr"),
    };
  });

  const filtered = rawQ
    ? entries.filter((e) => e.hayLo.includes(qLo) || e.hayTr.includes(qTr))
    : entries;

  filtered.sort((a, b) => {
    if (a.recentIdx !== b.recentIdx) return a.recentIdx - b.recentIdx;
    return a.domIdx - b.domIdx;
  });
  return filtered;
}

function renderTabSearchList(query = "") {
  const list = $("tabSearchList");
  if (!list) return;
  tabSearchMatches = getTabSearchEntries(query);
  if (tabSearchSelIdx >= tabSearchMatches.length) tabSearchSelIdx = Math.max(0, tabSearchMatches.length - 1);
  if (!tabSearchMatches.length) {
    list.innerHTML = `<div class="tab-search-empty">${escapeHtml(t("tabSearchNoMatch"))}</div>`;
    return;
  }
  list.innerHTML = "";
  tabSearchMatches.forEach((item, idx) => {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.setAttribute("role", "option");
    btn.className = "tab-search-item" + (idx === tabSearchSelIdx ? " active" : "");
    btn.dataset.searchTab = item.id;
    btn.setAttribute("aria-selected", idx === tabSearchSelIdx ? "true" : "false");
    const recHtml = item.isRecent ? `<span class="tab-search-recent">${escapeHtml(t("tabSearchRecent"))}</span>` : "";
    btn.innerHTML = `<span>${escapeHtml(item.label)}</span><span class="tab-search-meta">${recHtml}<span class="tab-search-cat">${escapeHtml(item.catLabel)}</span></span>`;
    btn.addEventListener("click", () => {
      closeTabSearch();
      jumpToTab(item.id);
    });
    list.appendChild(btn);
  });
}

function openTabSearch() {
  closeAllDropdowns();
  const modal = $("tabSearchModal");
  const inp = $("inpTabSearch");
  if (!modal) return;
  modal.classList.remove("hidden");
  tabSearchSelIdx = 0;
  if (inp) inp.value = "";
  renderTabSearchList("");
  requestAnimationFrame(() => inp?.focus());
}

function closeTabSearch() {
  $("tabSearchModal")?.classList.add("hidden");
}

function closeOpenPageModals() {
  closeAllDropdowns();
  closeTabSearch();
  $("wizardModal")?.classList.add("hidden");
  $("saveProjectModal")?.classList.add("hidden");
  $("addCompModal")?.classList.add("hidden");
  $("aboutModal")?.classList.add("hidden");
}

function activateTab(tabName) {
  closeOpenPageModals();
  if (activeCategory !== "all") {
    const allowed = TAB_CATEGORIES[activeCategory] || [];
    if (!allowed.includes(tabName)) {
      setActiveCategory(categoryOfTab(tabName), false);
    }
  }
  document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x.dataset.tab === tabName));
  document.querySelectorAll(".tab-panel").forEach((x) => x.classList.toggle("active", x.id === `tab-${tabName}`));
  document.dispatchEvent(new CustomEvent("detforge:tab-changed", { detail: tabName }));
  recordRecentTab(tabName);
  drawAllPlots();
  if (tabName === "calib") {
    requestAnimationFrame(() => {
      drawCalibPlots();
      drawUserComparePlots();
      redrawLabScan();
    });
    if (!$("selUcmpRun")?.value) loadUserCompareRuns();
    if (!lastValidationStatus) loadValidationStatus();
  }
}

function renderTree() {
  const host = $("modelTree");
  if (!host) return;
  host.innerHTML = "";
  for (const sec of getTreeSections()) {
    const g = document.createElement("div");
    g.className = "tree-group";
    g.textContent = sec.group;
    host.appendChild(g);

    for (const item of sec.items) {
      const el = document.createElement("div");
      el.className = "tree-node" + (selectedNode === item.id ? " active" : "");
      const countBadge = item.id === "files" && appState?.user_files?.length ? `${appState.user_files.length}` : item.tag;
      el.innerHTML = `<span>${item.label}</span><span class="node-tag">${countBadge}</span>`;
      el.addEventListener("click", () => {
        selectedNode = item.id;
        document.querySelector(".workbench")?.classList.remove("inspector-collapsed");
        renderTree();
        renderInspector();
        setTimeout(drawAllPlots, 40);
        if (item.id === "field") {
          activateTab("field");
          if (!lastField) runFieldSim(true);
        }
      });
      host.appendChild(el);
    }
  }
}

function renderFeatureTree() {
  window.dfCad3d?.refreshPanel?.();
}

function renderStages(stages) {
  const host = $("stageList");
  host.innerHTML = "";
  for (const st of stages) {
    const isHit = st.status === "CACHE_HIT";
    const row = document.createElement("div");
    row.className = "stage-row";
    row.innerHTML = `
      <span>${st.stage}</span>
      <span>
        <span class="${isHit ? "pill-hit" : "pill-comp"}">${isHit ? "HIT" : "RUN"}</span>
        <span class="muted"> ${st.elapsed_ms.toFixed(1)}ms</span>
      </span>`;
    row.title = `SHA-256 ${t("lblKey")}: ${st.cache_key}`;
    host.appendChild(row);
  }
}

function catalogByCategory(cats) {
  return (appState?.catalog || []).filter((c) => cats.includes(c.category));
}

async function ensureCadMeshLoaded(path, unit = "mm") {
  const key = `${path}|${unit}`;
  if (cadMeshCache.has(key)) return cadMeshCache.get(key);
  const res = await fetch("/api/cad-mesh", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ path, unit }),
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error || "CAD mesh load failed");
  cadMeshCache.set(key, data);
  if (data.sample_cad_files) appState.sample_cad_files = data.sample_cad_files;
  draw3D();
  return data;
}

async function preloadProjectCadMeshes() {
  if (!project) return;
  for (const g of project.geometry) {
    if (g.shape.kind === "external-cad" && g.shape.path) {
      try {
        await ensureCadMeshLoaded(g.shape.path, g.shape.unit || "mm");
      } catch (err) {
        setAdvisory(`CAD: ${err.message}`, "warn-text");
      }
    }
  }
}

function arrayBufferToBase64(buf) {
  const bytes = new Uint8Array(buf);
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(bin);
}

function populateProjectSelector(selectedPath) {
  const selProj = $("selProject");
  const projList = appState?.sample_projects || ["examples/lyso_sipm_tia.dfproj.json"];
  selProj.innerHTML = projList
    .map((p) => `<option value="${p}" ${p === selectedPath ? "selected" : ""}>${p.split("/").pop()}</option>`)
    .join("");
}

var galleryEntries = [];

function galleryText(e, base) {
  return e[`${base}_${currentLang}`] || e[`${base}_en`] || "";
}

function renderGallerySelector() {
  const sel = $("selGallery");
  if (!sel) return;
  const prev = sel.value;
  // blocked entries (missing library components) stay in gallery.json for the guided
  // assistant, but are not offered as runnable examples in the selector
  sel.innerHTML = galleryEntries
    .filter((e) => e.status !== "blocked")
    .map((e) => `<option value="${e.id}">${galleryText(e, "title")}</option>`)
    .join("");
  if (prev) sel.value = prev;
}

async function loadGallery() {
  try {
    const r = await fetch("/api/gallery");
    const d = await r.json();
    if (!r.ok) throw new Error(d.error || r.status);
    galleryEntries = d.entries || [];
    renderGallerySelector();
  } catch (err) {
    setAdvisory(`${t("galleryLoadErr")}: ${err.message}`, "err-text");
  }
}

async function runGalleryEntry() {
  const e = galleryEntries.find((x) => x.id === $("selGallery")?.value);
  if (!e) return;
  if (e.status === "blocked") {
    setAdvisory(galleryText(e, "blocked_reason"), "err-text");
    return;
  }
  if (e.kind === "coinc") {
    const a = e.args || {};
    activateTab("coinc");
    $("selCoincMode").value = a.mode;
    $("selCoincMode").dispatchEvent(new Event("change"));
    const set = (id, v) => {
      if (v !== undefined && $(id)) $(id).value = String(v);
    };
    set("inpCoincSep", a.separation_mm);
    set("inpCoincOff", a.source_offset_mm);
    set("inpCoincWin", a.coincidence_window_ns);
    set("selCoincDisc", a.discriminator);
    set("inpCoincEvents", a.events);
    await runCoincStudy();
    return;
  }
  if (e.kind === "pcb-sim") {
    const run = window.__dfPcbEditor?.runSimulationExample(e.args); // claims the first load before the tab opens
    activateTab("pcb");
    await run;
    return;
  }
  const done = new Promise((res) => {
    document.addEventListener("detforge:project", res, { once: true });
    setTimeout(res, 15000);
  });
  $("selProject").value = `examples/${e.project}`;
  $("selProject").dispatchEvent(new Event("change"));
  await done;
  activateTab("mca"); // the result, also when another tab was open
  $("btnRun").click();
}

function populateFieldSelector(selectedPath) {
  const sel = $("selFieldFile");
  const files = appState?.sample_field_files || [];
  const opts = files.map((f) => `<option value="${f}" ${f === selectedPath ? "selected" : ""}>${f}</option>`).join("");
  sel.innerHTML = opts;
  const sSemi = $("selSemiField");
  if (sSemi) sSemi.innerHTML = opts;
  if (!selectedPath) matchFieldFileToMaterial("selFieldFile", "selFieldMat");
  matchFieldFileToMaterial("selSemiField", "selSemiMat");
}

/** Material token a field file name declares (si / czt / cdte / hpge), or null. */
function fieldFileMaterial(path) {
  const low = String(path || "").toLowerCase().split("/").pop();
  if (low.includes("czt") || low.includes("cdznte")) return "czt";
  if (low.includes("cdte")) return "cdte";
  if (low.includes("hpge")) return "hpge";
  if (low.startsWith("si_") || low.includes("si_pin") || low.includes("silicon")) return "si";
  return null;
}

/** Selects the first field file whose material matches the chosen material, so the
 * field/material consistency check passes without an override; keeps the current
 * file when it already matches or when no example exists for that material. */
function matchFieldFileToMaterial(fileSelId, matSelId) {
  const fileSel = $(fileSelId);
  const mat = $(matSelId)?.value;
  if (!fileSel || !mat) return;
  if (fieldFileMaterial(fileSel.value) === mat) return;
  const hit = [...fileSel.options].find((o) => fieldFileMaterial(o.value) === mat);
  if (hit) fileSel.value = hit.value;
}

async function uploadExternalFiles(fileList) {
  if (!fileList || fileList.length === 0) return;
  for (const file of fileList) {
    try {
      setAdvisory(`⏳ ${file.name} (${(file.size / 1024).toFixed(1)} KB)...`);
      const b64 = arrayBufferToBase64(await file.arrayBuffer());
      const res = await fetch("/api/upload-file", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ filename: file.name, content_base64: b64, unit: "mm" }),
      });
      const data = await res.json();
      if (!res.ok) throw new Error(data.error || "Upload failed");

      appState.sample_projects = data.sample_projects;
      appState.sample_cad_files = data.sample_cad_files;
      appState.sample_field_files = data.sample_field_files;
      appState.user_files = data.user_files;
      if (data.catalog) appState.catalog = data.catalog;

      populateProjectSelector(data.kind === "project" ? data.rel_path : $("selProject").value);
      populateFieldSelector(data.kind === "field" ? data.rel_path : $("selFieldFile").value);

      if (data.kind === "project" && data.project) {
        project = data.project;
        lastRun = null;
        await preloadProjectCadMeshes();
        populateSweepParams();
        selectedNode = "parameters";
      } else if (data.kind === "cad" && data.cad) {
        cadMeshCache.set(`${data.rel_path}|mm`, data.cad);
        const scint = project.geometry.find((g) => g.role === "scintillator") || project.geometry[0];
        if (scint) {
          scint.shape = { kind: "external-cad", format: "stl", path: data.rel_path, unit: "mm" };
        }
        selectedNode = "geometry";
        activateTab("3d");
      } else if (data.kind === "spice") {
        selectedNode = "electronics";
      } else if (data.kind === "field") {
        activateTab("field");
        await runFieldSim(false);
      } else {
        filePreviewState = {
          name: data.filename,
          rel_path: data.rel_path,
          size_bytes: data.size_bytes,
          sha256: data.sha256,
          preview: data.preview || `[Binary · ${data.size_bytes} bytes · SHA ${data.sha256}]`,
        };
        selectedNode = "files";
      }

      renderTree();
      renderInspector();
      drawAllPlots();
      setAdvisory(`✓ ${data.message}`);
    } catch (err) {
      setAdvisory(`${tf("errOf", { what: t("lblUpload") })} (${file.name}): ${err.message}`, "err-text");
    }
  }
}

async function previewWorkspaceFile(relPath) {
  try {
    const res = await fetch("/api/read-user-file", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ rel_path: relPath }),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || "Cannot read file");
    filePreviewState = data;
    renderInspector();
  } catch (err) {
    setAdvisory(`${tf("errOf", { what: t("lblFilePreview") })}: ${err.message}`, "err-text");
  }
}

// --- Field-level schema validation (POST /api/validate → issues[{path,message}]) ---
const FIELD_ID_PATHS = {
  inpScint: "scintillator_component_id",
  inpParticle: "source.particle",
  inpEnergy: "source.energy_kev",
  inpEvents: "source.events",
  inpSrcActMbq: "source.activity_bq",
  inpSrcDistMm: "source.distance_mm",
  inpSensor: "sensor.component_id",
  inpBias: "sensor.bias_v",
  inpLce: "sensor.optical_collection_eff",
  inpCircuit: "electronics.circuit_component_id",
  inpRf: "electronics.feedback_r_ohm",
  inpBw: "electronics.bandwidth_mhz",
  inpRail: "electronics.rail_v",
  inpBins: "study.mca_bins",
};
let fieldValidationTimer = null;
let fieldValidationSeq = 0;
let fieldValidationHooked = false;

function inspectorFieldPath(el) {
  if (el.dataset.param) return `parameters.${el.dataset.param}.expr`;
  const card = el.closest(".field-card");
  const gidx = card?.querySelector("[data-gkind]")?.dataset.gkind;
  if (el.dataset.gfield && gidx != null) return `geometry[${gidx}].shape.${el.dataset.gfield}`;
  if (el.dataset.cadpath != null) return `geometry[${el.dataset.cadpath}].shape.path`;
  if (el.dataset.cadunit != null) return `geometry[${el.dataset.cadunit}].shape.unit`;
  return FIELD_ID_PATHS[el.id] || null;
}

function scheduleFieldValidation(delayMs = 400) {
  if (!fieldValidationHooked) {
    const body = $("inspectorBody");
    if (body) {
      fieldValidationHooked = true;
      for (const ev of ["input", "change"]) body.addEventListener(ev, () => scheduleFieldValidation());
    }
  }
  clearTimeout(fieldValidationTimer);
  fieldValidationTimer = setTimeout(runFieldValidation, delayMs);
}

async function runFieldValidation() {
  if (!project) return;
  const seq = ++fieldValidationSeq;
  let issues = [];
  try {
    const res = await fetch("/api/validate", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(project),
    });
    const d = await res.json();
    if (res.ok) issues = [];
    else if (Array.isArray(d.issues)) issues = d.issues.filter((i) => i.path);
    else return; // not a validation reply (legacy server, bad request): stay silent
  } catch {
    return;
  }
  if (seq !== fieldValidationSeq) return; // a newer edit superseded this reply
  applyFieldIssues(issues);
}

function applyFieldIssues(issues) {
  const body = $("inspectorBody");
  if (!body) return;
  body.querySelectorAll(".field-err-msg, .field-err-summary").forEach((n) => n.remove());
  body.querySelectorAll(".field-invalid").forEach((n) => {
    n.classList.remove("field-invalid");
    n.removeAttribute("aria-invalid");
  });
  const matched = new Set();
  body.querySelectorAll("input, select").forEach((el) => {
    const path = inspectorFieldPath(el);
    if (!path) return;
    const hits = issues.filter((i) => i.path === path);
    if (!hits.length) return;
    hits.forEach((h) => matched.add(h));
    el.classList.add("field-invalid");
    el.setAttribute("aria-invalid", "true");
    const msg = document.createElement("div");
    msg.className = "field-err-msg small";
    msg.textContent = hits.map((h) => h.message).join("; ");
    (el.closest(".param-grid, .field-row") || el.parentElement).after(msg);
  });
  // Issues on fields that are not shown in this panel stay visible as a summary.
  const rest = issues.filter((i) => !matched.has(i));
  if (rest.length) {
    const box = document.createElement("div");
    box.className = "field-card field-err-summary small";
    const h = document.createElement("h4");
    h.textContent = `${t("lblValidation")} (${rest.length})`;
    box.appendChild(h);
    for (const i of rest) {
      const row = document.createElement("div");
      row.textContent = `${i.path}: ${i.message}`;
      box.appendChild(row);
    }
    body.prepend(box);
  }
}

function renderInspector() {
  renderInspectorCore();
  scheduleFieldValidation(0);
}

function renderInspectorCore() {
  if (!project) return;
  const body = $("inspectorBody");
  body.innerHTML = "";

  if (selectedNode === "parameters") {
    $("inspectorTitle").textContent = t("titleParams");
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `<h4>${t("cardParams")}</h4>`;
    for (const [key, def] of Object.entries(project.parameters)) {
      const row = document.createElement("div");
      row.className = "param-grid";
      row.innerHTML = `
        <span class="param-name" title="${def.description || ""}">${key}</span>
        <input type="text" data-param="${key}" value="${def.expr}" />
        <span class="param-unit" title="${def.unit}">${def.unit}</span>`;
      row.querySelector("input").addEventListener("input", (e) => {
        project.parameters[key].expr = e.target.value;
        refreshSensorBiasWarnings();
        draw3D();
      });
      card.appendChild(row);
    }
    body.appendChild(card);

    const tip = document.createElement("div");
    tip.className = "field-card small muted";
    tip.innerHTML = `<div class="tip-text">${t("tipParams")}</div>`;
    body.appendChild(tip);
    return;
  }

  if (selectedNode === "files") {
    $("inspectorTitle").textContent = t("titleFiles");
    const intro = document.createElement("div");
    intro.className = "field-card small muted";
    intro.innerHTML = `
      <div class="tip-text">${t("filesDesc")}</div>
      <label class="btn primary small-btn" style="cursor:pointer; text-align:center; margin-top:6px;">
        ${t("btnPickAny")}
        <input type="file" id="inpFilesNodeUpload" multiple style="display:none;" />
      </label>`;
    body.appendChild(intro);
    intro.querySelector("#inpFilesNodeUpload").addEventListener("change", (e) => {
      uploadExternalFiles(e.target.files);
      e.target.value = "";
    });

    const typesCard = document.createElement("div");
    typesCard.className = "field-card small";
    typesCard.innerHTML = `<h4>${t("ftTitle")}</h4><div class="muted">${t("ftLoading")}</div>`;
    body.appendChild(typesCard);
    const FT_EN = {
      dfproj: { label: "DetForge project", used_in: "Files node / project selector (POST /api/upload-file)", note: "JSON files not matching the schema are rejected." },
      "csv-spectrum": { label: "Spectrum CSV", used_in: "User measurement comparison (POST /api/user-compare)", note: "First column energy or channel, second column counts; header row required." },
      npes: { label: "NPES JSON (v2)", used_in: "User measurement comparison, NPES import (POST /api/import-npes)", note: "NPESv2 only; reads the first energy spectrum." },
      mca: { label: "Amptek PMCA .mca", used_in: "User measurement comparison (POST /api/user-compare)", note: "<<PMCA SPECTRUM>> ... <<DATA>> ... <<END>> text format." },
      xlsx: { label: "Excel workbook", used_in: "Calibration import (df-calib import_file; first sheet, first row header)", note: "Legacy .xls unsupported; save as .xlsx. Macro/encrypted files are rejected." },
      "scope-csv": { label: "Oscilloscope / DAQ CSV", used_in: "Hardware bridge (POST /api/hardware-bridge)", note: "t_ns, ch1_mv[, ch2_mv]; at least 4 numeric rows. Seconds are converted to ns." },
      spice: { label: "SPICE deck / subcircuit", used_in: "Electronics node (POST /api/upload-file, /api/import-spice)", note: "Requires at least one .subckt definition." },
      stl: { label: "STL (CAD mesh)", used_in: "Geometry node, 3D tab (POST /api/upload-file)", note: "ASCII or binary STL; unit defaults to mm." },
      "comsol-field": { label: "COMSOL field table", used_in: "Field tab (POST /api/upload-file)", note: "Regular grid with x, y, and potential columns." },
      "kicad-mod": { label: "KiCad footprint (.kicad_mod)", used_in: "—", note: "Unsupported: PCB footprints are not imported. Enter dimensions in Geometry." },
      gdml: { label: "GDML geometry", used_in: "—", note: "Unsupported: export geometry as STL and upload." },
    };
    fetch("/api/file-types").then((r) => r.json()).then((d) => {
      const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
      const row = (x) => {
        const loc = currentLang === "en" && FT_EN[x.id] ? FT_EN[x.id] : x;
        return `<tr><td>${esc(loc.label)}</td><td><code>${esc(x.extensions.join(" "))}</code></td><td>${x.status === "supported" ? esc(loc.used_in) : `<b>${t("ftUnsupported")}</b>`}</td><td class="muted">${esc(loc.note)}<br><code>${esc(x.example)}</code></td></tr>`;
      };
      typesCard.innerHTML = `<h4>${t("ftTitle")}</h4>
        <table class="small" style="width:100%; border-collapse:collapse;"><tr><th>${t("ftColType")}</th><th>${t("ftColExt")}</th><th>${t("ftColUsage")}</th><th>${t("ftColNote")}</th></tr>${(d.types || []).map(row).join("")}</table>
        <div class="muted" style="margin-top:4px;">${t("ftFooterNote")}</div>`;
    }).catch(() => { typesCard.innerHTML = `<h4>${t("ftTitle")}</h4><div class="muted">${t("ftLoadFailed")}</div>`; });

    const listCard = document.createElement("div");
    listCard.className = "field-card";
    listCard.innerHTML = `<h4>${t("nodeFiles")} (${appState?.user_files?.length || 0})</h4>`;
    const files = appState?.user_files || [];
    if (files.length === 0) {
      listCard.innerHTML += `<div class="small muted">${t("noFiles")}</div>`;
    } else {
      for (const f of files) {
        const row = document.createElement("div");
        row.className = "file-item-row";
        row.innerHTML = `
          <div style="min-width:0; flex:1;">
            <div class="small" style="overflow:hidden; text-overflow:ellipsis; white-space:nowrap;" title="${f.rel_path}"><b>${f.name}</b></div>
            <div class="small muted"><span class="node-tag">${f.category.toUpperCase()}</span> ${(f.size_bytes / 1024).toFixed(1)} KB · ${f.sha256}</div>
          </div>
          <button class="btn small-btn" data-prev="${f.rel_path}">${t("btnPreview")}</button>`;
        row.querySelector("[data-prev]").addEventListener("click", () => previewWorkspaceFile(f.rel_path));
        listCard.appendChild(row);
      }
    }
    body.appendChild(listCard);

    if (filePreviewState) {
      const pv = document.createElement("div");
      pv.className = "field-card";
      pv.innerHTML = `
        <h4>${filePreviewState.name} (${(filePreviewState.size_bytes / 1024).toFixed(1)} KB · ${filePreviewState.sha256})</h4>
        <pre class="file-preview-pre"></pre>`;
      pv.querySelector("pre").textContent = filePreviewState.preview;
      body.appendChild(pv);
    }
    return;
  }

  if (selectedNode === "geometry") {
    $("inspectorTitle").textContent = t("titleGeo");
    const cadOpts = appState?.sample_cad_files || [];
    project.geometry.forEach((node, idx) => {
      const card = document.createElement("div");
      card.className = "field-card";
      const isBox = node.shape.kind === "box";
      const isCyl = node.shape.kind === "cylinder";
      const isCad = node.shape.kind === "external-cad";
      const isHex = node.shape.kind === "hex-prism";
      card.innerHTML = `
        <h4>${node.id} (${node.role})</h4>
        <div class="field-row">
          <label><span>${t("geoShapeLabel")}</span></label>
          <select data-gkind="${idx}">
            <option value="box" ${isBox ? "selected" : ""}>Box (x, y, z)</option>
            <option value="cylinder" ${isCyl ? "selected" : ""}>Cylinder (r, length)</option>
            <option value="hex-prism" ${isHex ? "selected" : ""}>${t("shapeHex")}</option>
            <option value="external-cad" ${isCad ? "selected" : ""}>External CAD Mesh (.stl)</option>
          </select>
        </div>`;

      if (isHex) {
        card.innerHTML += `
          <div class="param-grid"><span class="param-name">across flats</span><input type="text" data-gfield="across_flats_mm" value="${node.shape.across_flats_mm}" /><span class="param-unit">mm</span></div>
          <div class="param-grid"><span class="param-name">length</span><input type="text" data-gfield="length_mm" value="${node.shape.length_mm}" /><span class="param-unit">mm</span></div>`;
      }
      if (isBox) {
        card.innerHTML += `
          <div class="param-grid"><span class="param-name">x_mm</span><input type="text" data-gfield="x_mm" value="${node.shape.x_mm}" /><span class="param-unit">mm</span></div>
          <div class="param-grid"><span class="param-name">y_mm</span><input type="text" data-gfield="y_mm" value="${node.shape.y_mm}" /><span class="param-unit">mm</span></div>
          <div class="param-grid"><span class="param-name">z_mm</span><input type="text" data-gfield="z_mm" value="${node.shape.z_mm}" /><span class="param-unit">mm</span></div>`;
      } else if (isCyl) {
        card.innerHTML += `
          <div class="param-grid"><span class="param-name">radius</span><input type="text" data-gfield="radius_mm" value="${node.shape.radius_mm}" /><span class="param-unit">mm</span></div>
          <div class="param-grid"><span class="param-name">length</span><input type="text" data-gfield="length_mm" value="${node.shape.length_mm}" /><span class="param-unit">mm</span></div>`;
      } else if (isCad) {
        const curPath = node.shape.path || cadOpts[0] || "examples/cad/hex_lyso_prism.stl";
        const curUnit = node.shape.unit || "mm";
        const allPaths = cadOpts.includes(curPath) ? cadOpts : [curPath, ...cadOpts];
        const cached = cadMeshCache.get(`${curPath}|${curUnit}`);
        const statsHtml = cached
          ? `<div class="small muted tip-text">Tris: <b>${cached.summary.triangle_count}</b> · Size: ${cached.summary.size_mm.map((v) => v.toFixed(2)).join("×")} mm · Vol: <b>${cached.summary.volume_mm3.toFixed(2)} mm³</b> · SHA: ${cached.summary.sha256.slice(0, 10)}</div>`
          : `<div class="small muted">Loading STL...</div>`;

        card.innerHTML += `
          <div class="field-row">
            <label><span>STL Mesh</span></label>
            <select data-cadpath="${idx}">
              ${allPaths.map((p) => `<option value="${p}" ${p === curPath ? "selected" : ""}>${p}</option>`).join("")}
            </select>
          </div>
          <div class="field-row">
            <label><span>${t("geoUnitLabel")}</span></label>
            <select data-cadunit="${idx}">
              ${["mm", "cm", "m", "um", "in"].map((u) => `<option value="${u}" ${u === curUnit ? "selected" : ""}>${u}</option>`).join("")}
            </select>
          </div>
          <div class="field-row">
            <label><span>Upload .stl</span></label>
            <input type="file" data-cadupload="${idx}" accept=".stl" />
          </div>
          ${statsHtml}`;
      }

      card.querySelector(`[data-gkind="${idx}"]`).addEventListener("change", async (e) => {
        if (e.target.value === "cylinder") {
          node.shape = { kind: "cylinder", radius_mm: "6.0", length_mm: node.role === "scintillator" ? "L_scint" : "2.0" };
        } else if (e.target.value === "hex-prism") {
          node.shape = { kind: "hex-prism", across_flats_mm: "3.0", length_mm: node.role === "scintillator" ? "L_scint" : "2.0" };
        } else if (e.target.value === "external-cad") {
          const defPath = cadOpts[0] || "examples/cad/hex_lyso_prism.stl";
          node.shape = { kind: "external-cad", format: "stl", path: defPath, unit: "mm" };
          await ensureCadMeshLoaded(defPath, "mm");
        } else {
          node.shape = { kind: "box", x_mm: "3.0", y_mm: "3.0", z_mm: node.role === "scintillator" ? "L_scint" : "1.35" };
        }
        renderInspector();
        draw3D();
      });

      card.querySelectorAll("[data-gfield]").forEach((inp) => {
        inp.addEventListener("input", (e) => {
          node.shape[e.target.dataset.gfield] = e.target.value;
          draw3D();
        });
      });

      card.querySelector(`[data-cadpath="${idx}"]`)?.addEventListener("change", async (e) => {
        node.shape.path = e.target.value;
        await ensureCadMeshLoaded(node.shape.path, node.shape.unit || "mm");
        renderInspector();
      });
      card.querySelector(`[data-cadunit="${idx}"]`)?.addEventListener("change", async (e) => {
        node.shape.unit = e.target.value;
        await ensureCadMeshLoaded(node.shape.path, node.shape.unit);
        renderInspector();
      });
      card.querySelector(`[data-cadupload="${idx}"]`)?.addEventListener("change", async (e) => {
        if (e.target.files?.length) await uploadExternalFiles(e.target.files);
      });

      body.appendChild(card);
    });
    // Multi-layer Shielding & Collimator Editor (NIST XCOM / Beer-Lambert)
    if (!Array.isArray(project.shielding_layers)) project.shielding_layers = [];
    const scard = document.createElement("div");
    scard.className = "field-card";
    const mats = ["Pb", "W", "Cu", "Al", "Fe", "HDPE", "Water", "Concrete"];
    let rowsHtml = "";
    if (project.shielding_layers.length === 0) {
      rowsHtml = `<div class="small muted" style="margin:4px 0;">${t("shieldEmptyHint")}</div>`;
    } else {
      rowsHtml = `<div class="shield-row" style="background:transparent; border:none; padding:0 6px; margin-bottom:2px; font-size:10px; color:var(--muted);">
        <span>${t("lblShieldMat")}</span><span>${t("lblShieldThick")}</span><span>${t("lblShieldAper")}</span><span></span>
      </div>`;
      project.shielding_layers.forEach((lay, li) => {
        const opts = mats.map((m) => `<option value="${m}" ${lay.material === m ? "selected" : ""}>${m}</option>`).join("");
        const aperVal = lay.aperture_mm != null ? lay.aperture_mm : "";
        rowsHtml += `<div class="shield-row">
          <select data-sh-mat="${li}">${opts}</select>
          <input type="number" step="0.5" min="0" max="5000" data-sh-thick="${li}" value="${lay.thickness_mm}" />
          <input type="number" step="0.5" min="0" max="500" data-sh-aper="${li}" value="${aperVal}" placeholder="—" title="${t("shieldApertureTitle")}" />
          <button type="button" class="btn small-btn" data-sh-del="${li}" style="padding:2px 5px;">✕</button>
        </div>`;
      });
    }
    scard.innerHTML = `
      <h4>🛡 ${t("shieldCardTitle")}</h4>
      <div class="shield-presets">
        <button type="button" class="btn small-btn" data-sh-pre="pb6">+ 6mm Pb</button>
        <button type="button" class="btn small-btn" data-sh-pre="wcol">+ W Collim Ø2</button>
        <button type="button" class="btn small-btn" data-sh-pre="cu2">+ 2mm Cu</button>
        <button type="button" class="btn small-btn" data-sh-pre="al20">+ 20mm Al</button>
      </div>
      ${rowsHtml}
      <button type="button" id="btnAddShieldLayer" class="btn small-btn import-btn" style="width:100%; margin-top:4px;">${t("btnAddShield")}</button>
    `;
    scard.querySelector("#btnAddShieldLayer")?.addEventListener("click", () => {
      project.shielding_layers.push({ material: "Pb", thickness_mm: 6.0 });
      renderInspector();
      draw3D();
    });
    scard.querySelectorAll("[data-sh-pre]").forEach((b) => {
      b.addEventListener("click", () => {
        const p = b.dataset.shPre;
        if (p === "pb6") project.shielding_layers.push({ material: "Pb", thickness_mm: 6.0 });
        else if (p === "wcol") project.shielding_layers.push({ material: "W", thickness_mm: 10.0, aperture_mm: 2.0 });
        else if (p === "cu2") project.shielding_layers.push({ material: "Cu", thickness_mm: 2.0 });
        else if (p === "al20") project.shielding_layers.push({ material: "Al", thickness_mm: 20.0 });
        renderInspector();
        draw3D();
      });
    });
    scard.querySelectorAll("[data-sh-mat]").forEach((el) => {
      el.addEventListener("change", () => {
        project.shielding_layers[Number(el.dataset.shMat)].material = el.value;
        draw3D();
      });
    });
    scard.querySelectorAll("[data-sh-thick]").forEach((el) => {
      el.addEventListener("input", () => {
        const v = Number(el.value);
        if (Number.isFinite(v) && v >= 0) {
          project.shielding_layers[Number(el.dataset.shThick)].thickness_mm = v;
          draw3D();
        }
      });
    });
    scard.querySelectorAll("[data-sh-aper]").forEach((el) => {
      el.addEventListener("input", () => {
        const raw = el.value.trim();
        const lay = project.shielding_layers[Number(el.dataset.shAper)];
        if (!raw) delete lay.aperture_mm;
        else {
          const v = Number(raw);
          if (Number.isFinite(v) && v > 0) lay.aperture_mm = v;
          else delete lay.aperture_mm;
        }
        draw3D();
      });
    });
    scard.querySelectorAll("[data-sh-del]").forEach((el) => {
      el.addEventListener("click", () => {
        project.shielding_layers.splice(Number(el.dataset.shDel), 1);
        renderInspector();
        draw3D();
      });
    });
    body.appendChild(scard);
    return;
  }

  if (selectedNode === "field") {
    $("inspectorTitle").textContent = t("titleField");
    const card = document.createElement("div");
    card.className = "field-card small muted";
    card.innerHTML = `
      <h4>COMSOL 6.x → Shockley–Ramo → SPICE</h4>
      <div class="tip-text">${currentLang === "tr"
        ? "COMSOL 6.x Regular Grid <code>.txt</code> alan dosyasını (<code>V</code>, <code>es.Ex/Ez</code>, <code>Vw</code>, <code>Ewx/Ewz</code>) <b>COMSOL Alan &amp; Shockley–Ramo</b> sekmesinden yükleyin; 3B Canali + RK4 sürüklenme ile tam <i>∫i dt = q ΔΦ<sub>w</sub></i> doğrulaması yapılıp LTspice/ngspice devresine sürülür."
        : "Import any COMSOL 6.x regular-grid <code>.txt</code> export (<code>V</code>, <code>es.Ex/Ez</code>, <code>Vw</code>, <code>Ewx/Ewz</code>) in the <b>COMSOL Field &amp; Shockley–Ramo</b> tab to run 3D Canali + RK4 drift and drive LTspice/ngspice."}</div>`;
    body.appendChild(card);
    return;
  }

  if (selectedNode === "scintillator") {
    $("inspectorTitle").textContent = t("titleScint");
    const opts = catalogByCategory(["scintillator"]);
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `
      <h4>${t("nodeScint")}</h4>
      <div class="field-row">
        <label><span>Catalog</span></label>
        <select id="inpScint">
          ${opts.map((c) => `<option value="${c.id}" ${c.id === project.scintillator_component_id ? "selected" : ""}>${c.vendor} — ${c.part_number}</option>`).join("")}
        </select>
      </div>
      <div id="scintDesc" class="small muted tip-text"></div>`;
    body.appendChild(card);
    const updateDesc = () => {
      const c = opts.find((x) => x.id === project.scintillator_component_id);
      if (c) $("scintDesc").textContent = `${c.description} · Light yield: ${c.parameters.light_yield_ph_per_mev || "-"} ph/MeV · Decay: ${c.parameters.decay_time_ns || "-"} ns`;
    };
    $("inpScint").addEventListener("change", (e) => {
      project.scintillator_component_id = e.target.value;
      const g = project.geometry.find((x) => x.role === "scintillator");
      if (g) g.component_ref = e.target.value;
      updateDesc();
    });
    updateDesc();
    return;
  }

  if (selectedNode === "source") {
    $("inspectorTitle").textContent = t("titleSource");
    const isotopes = [
      { id: "", label: currentLang === "tr" ? "Özel Tek Enerji (Monoenerjetik)" : "Custom Monoenergetic", particle: null, e: null },
      { id: "Cs-137", label: "Cs-137 (661.7 + 32.2 keV Ba-K)", particle: "gamma", e: "661.66" },
      { id: "Co-60", label: "Co-60 (1173.2 & 1332.5 keV)", particle: "gamma", e: "1332.49" },
      { id: "Na-22", label: "Na-22 (511 & 1274.5 keV)", particle: "gamma", e: "1274.53" },
      { id: "Am-241", label: "Am-241 (59.5 + 17.8 keV Np-L)", particle: "gamma", e: "59.54" },
      { id: "Ba-133", label: "Ba-133 (31 / 81 / 303 / 356 / 384 keV)", particle: "gamma", e: "356.01" },
      { id: "Co-57", label: "Co-57 (122.1 & 136.5 keV)", particle: "gamma", e: "122.06" },
      { id: "K-40", label: "K-40 (1460.8 keV)", particle: "gamma", e: "1460.82" },
      { id: "Cosmic-Muon", label: "Cosmic Muon (4 GeV = PDG mean at ground · cos²θ)", particle: "mu-", e: "4000000.0" },
    ];
    const curIso = project.source.isotope || "";
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `
      <h4>Geant4 / LOD-0 Particle Gun</h4>
      <div class="field-row"><label><span>${currentLang === "tr" ? "Radyoizotop / Kaynak" : "Radioisotope / Source"}</span></label>
        <select id="inpIsotope">
          ${isotopes.map((iso) => `<option value="${iso.id}" ${iso.id === curIso ? "selected" : ""}>${iso.label}</option>`).join("")}
        </select>
      </div>
      <div class="field-row"><label><span>Particle</span></label>
        <select id="inpParticle">
          ${["gamma", "e-", "mu-", "proton"].map((p) => `<option value="${p}" ${project.source.particle === p ? "selected" : ""}>${p}</option>`).join("")}
        </select>
      </div>
      <div class="field-row"><label><span>Energy (keV)</span></label><input type="text" id="inpEnergy" value="${project.source.energy_kev}" /></div>
      <div class="field-row"><label><span>Events</span></label><input type="number" id="inpEvents" min="200" max="50000" step="500" value="${project.source.events}" /></div>
      <div class="field-row"><label><span>PRNG Seed</span></label><input type="number" id="inpSeed" value="${project.source.seed}" /></div>
      <div class="field-row"><label><span>${t("lblDtModel")}</span></label>
        <select id="inpSrcDtModel">
          <option value="none" ${(!project.source.dead_time_model || project.source.dead_time_model === "none") ? "selected" : ""}>${t("optDtNone")}</option>
          <option value="non-paralyzable" ${project.source.dead_time_model === "non-paralyzable" ? "selected" : ""}>Non-Paralyzable</option>
          <option value="paralyzable" ${project.source.dead_time_model === "paralyzable" ? "selected" : ""}>Paralyzable</option>
        </select>
      </div>
      <div class="field-row"><label><span>${t("lblDtActMbq")}</span></label><input type="number" id="inpSrcActMbq" min="0" step="0.5" placeholder="0" value="${project.source.activity_bq != null ? (project.source.activity_bq / 1e6) : ""}" /></div>
      <div class="field-row"><label><span>${t("lblDtDistMm")}</span></label><input type="number" id="inpSrcDistMm" min="1" step="5" placeholder="50" value="${project.source.distance_mm != null ? project.source.distance_mm : ""}" /></div>`;
    body.appendChild(card);

    // Multi-Isotope Mixture Card (Task 3)
    if (!Array.isArray(project.source.isotope_mix)) project.source.isotope_mix = [];
    const mixIsos = ["Cs-137", "Co-60", "Na-22", "Am-241", "Ba-133", "Co-57", "K-40", "Cosmic-Muon"];
    const mixCard = document.createElement("div");
    mixCard.className = "field-card";
    const mixRows = project.source.isotope_mix.map((m, mi) => `
      <div class="shield-row" style="grid-template-columns: 1fr 78px 28px;">
        <select data-mix-iso="${mi}">
          ${mixIsos.map((id) => `<option value="${id}" ${m.isotope === id ? "selected" : ""}>${id}</option>`).join("")}
        </select>
        <input type="number" step="0.1" min="0" data-mix-w="${mi}" value="${m.weight}" title="Weight" />
        <button type="button" class="btn small-btn" data-mix-del="${mi}" style="padding:2px 5px;">✕</button>
      </div>`).join("");
    mixCard.innerHTML = `
      <h4>⚗ ${t("lblIsoMixTitle")}</h4>
      <div class="shield-presets">
        <button type="button" class="btn small-btn" data-mix-pre="cs_co">Cs-137 + Co-60</button>
        <button type="button" class="btn small-btn" data-mix-pre="na_am">Na-22 + Am-241</button>
        <button type="button" class="btn small-btn" data-mix-pre="clear">${t("btnClear")}</button>
      </div>
      ${mixRows || `<div class="small muted" style="margin:4px 0;">${currentLang === "tr" ? "Tek kaynak aktif. Çoklu spektrum için karışım ekleyin." : "Single source active. Add nuclides for a mixed spectrum."}</div>`}
      <button type="button" id="btnAddIsoMix" class="btn small-btn import-btn" style="width:100%; margin-top:4px;">${t("btnAddIsoMix")}</button>`;
    body.appendChild(mixCard);

    mixCard.querySelector("#btnAddIsoMix")?.addEventListener("click", () => {
      project.source.isotope_mix.push({ isotope: "Cs-137", weight: 1.0 });
      renderInspector();
    });
    mixCard.querySelectorAll("[data-mix-pre]").forEach((b) => {
      b.addEventListener("click", () => {
        const k = b.dataset.mixPre;
        if (k === "cs_co") {
          project.source.isotope_mix = [{ isotope: "Cs-137", weight: 1.0 }, { isotope: "Co-60", weight: 1.0 }];
          project.source.particle = "gamma";
        } else if (k === "na_am") {
          project.source.isotope_mix = [{ isotope: "Na-22", weight: 1.0 }, { isotope: "Am-241", weight: 1.0 }];
          project.source.particle = "gamma";
        } else {
          project.source.isotope_mix = [];
        }
        renderInspector();
      });
    });
    mixCard.querySelectorAll("[data-mix-iso]").forEach((el) => {
      el.addEventListener("change", () => {
        project.source.isotope_mix[Number(el.dataset.mixIso)].isotope = el.value;
      });
    });
    mixCard.querySelectorAll("[data-mix-w]").forEach((el) => {
      el.addEventListener("input", () => {
        const v = parseFloat(el.value);
        if (Number.isFinite(v) && v >= 0) project.source.isotope_mix[Number(el.dataset.mixW)].weight = v;
      });
    });
    mixCard.querySelectorAll("[data-mix-del]").forEach((el) => {
      el.addEventListener("click", () => {
        project.source.isotope_mix.splice(Number(el.dataset.mixDel), 1);
        renderInspector();
      });
    });
    $("inpIsotope").addEventListener("change", (e) => {
      const val = e.target.value;
      project.source.isotope = val ? val : undefined;
      const picked = isotopes.find((x) => x.id === val);
      if (picked && picked.particle) {
        project.source.particle = picked.particle;
        if ($("inpParticle")) $("inpParticle").value = picked.particle;
        if (project.parameters?.E_gamma && project.source.energy_kev.trim() === "E_gamma") {
          project.parameters.E_gamma.expr = picked.e;
        } else {
          project.source.energy_kev = picked.e;
          if ($("inpEnergy")) $("inpEnergy").value = picked.e;
        }
      }
    });
    $("inpParticle").addEventListener("change", (e) => (project.source.particle = e.target.value));
    $("inpEnergy").addEventListener("input", (e) => (project.source.energy_kev = e.target.value));
    $("inpEvents").addEventListener("input", (e) => (project.source.events = Math.max(100, Number(e.target.value) || 1000)));
    $("inpSeed").addEventListener("input", (e) => (project.source.seed = Number(e.target.value) || 2026));
    $("inpSrcDtModel")?.addEventListener("change", (e) => {
      project.source.dead_time_model = e.target.value;
      syncDeadTimeUiFromProject();
    });
    $("inpSrcActMbq")?.addEventListener("input", (e) => {
      const v = parseFloat(e.target.value);
      if (Number.isFinite(v) && v > 0) project.source.activity_bq = v * 1e6;
      else delete project.source.activity_bq;
      syncDeadTimeUiFromProject();
    });
    $("inpSrcDistMm")?.addEventListener("input", (e) => {
      const v = parseFloat(e.target.value);
      if (Number.isFinite(v) && v > 0) project.source.distance_mm = v;
      else delete project.source.distance_mm;
      syncDeadTimeUiFromProject();
    });
    return;
  }

  if (selectedNode === "sensor") {
    $("inspectorTitle").textContent = t("titleSensor");
    const opts = catalogByCategory(["sipm", "pmt"]);
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `
      <h4>${t("nodeSensor")}</h4>
      <div class="field-row"><label><span>Sensor</span></label>
        <select id="inpSensor">
          ${opts.map((c) => `<option value="${c.id}" ${c.id === project.sensor.component_id ? "selected" : ""}>${c.vendor} — ${c.part_number} (${c.category.toUpperCase()})</option>`).join("")}
        </select>
      </div>
      <div class="field-row"><label><span>Bias (V)</span></label><input type="text" id="inpBias" value="${project.sensor.bias_v}" /></div>
      <div id="sensorBiasWarn" class="small warn-text hidden" style="padding:5px 7px; border:1px solid rgba(251,191,36,0.45); border-radius:6px; background:rgba(245,158,11,0.08);"></div>
      <div class="field-row"><label><span>LCE (0–1)</span></label><input type="number" id="inpLce" min="0.05" max="1.0" step="0.05" value="${project.sensor.optical_collection_eff}" /></div>
      <div id="sensorDesc" class="small muted tip-text"></div>`;
    body.appendChild(card);
    const updateDesc = () => {
      const c = opts.find((x) => x.id === project.sensor.component_id);
      if (c) $("sensorDesc").textContent = `${c.description} · ${t("lblCurves")}: ${c.curve_names.join(", ") || "—"}`;
      refreshSensorBiasWarnings();
    };
    $("inpSensor").addEventListener("change", (e) => {
      project.sensor.component_id = e.target.value;
      const g = project.geometry.find((x) => x.role === "sensor");
      if (g) g.component_ref = e.target.value;
      const nomV = applyNominalSensorBias(e.target.value);
      if ($("inpBias")) $("inpBias").value = project.sensor.bias_v;
      populateSweepParams();
      updateDesc();
      if (nomV != null) {
        setAdvisory(currentLang === "tr"
          ? `✓ Sensör değiştirildi → nominal çalışma gerilimi V_bias = ${nomV} V olarak ayarlandı.`
          : `✓ Sensor switched → nominal operating bias automatically set to V_bias = ${nomV} V.`);
      }
    });
    $("inpBias").addEventListener("input", (e) => {
      project.sensor.bias_v = e.target.value;
      refreshSensorBiasWarnings();
    });
    $("inpLce").addEventListener("input", (e) => (project.sensor.optical_collection_eff = Number(e.target.value) || 0.45));
    updateDesc();
    return;
  }

  if (selectedNode === "electronics") {
    $("inspectorTitle").textContent = t("titleElec");
    const opts = catalogByCategory(["circuit"]);
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `
      <h4>${t("nodeElec")}</h4>
      <div class="field-row"><label><span>Circuit SPICE</span></label>
        <select id="inpCircuit">
          ${opts.map((c) => `<option value="${c.id}" ${c.id === project.electronics.circuit_component_id ? "selected" : ""}>${c.vendor} — ${c.part_number}</option>`).join("")}
        </select>
      </div>
      <div class="field-row"><label><span>R_f (Ohm)</span></label><input type="text" id="inpRf" value="${project.electronics.feedback_r_ohm}" /></div>
      <div class="field-row"><label><span>BW (MHz)</span></label><input type="text" id="inpBw" value="${project.electronics.bandwidth_mhz}" /></div>
      <div class="field-row"><label><span>±V_rail (V)</span></label><input type="number" id="inpRail" min="1.0" max="15.0" step="0.1" value="${project.electronics.rail_v}" /></div>`;
    body.appendChild(card);
    $("inpCircuit").addEventListener("change", (e) => (project.electronics.circuit_component_id = e.target.value));
    $("inpRf").addEventListener("input", (e) => (project.electronics.feedback_r_ohm = e.target.value));
    $("inpBw").addEventListener("input", (e) => (project.electronics.bandwidth_mhz = e.target.value));
    $("inpRail").addEventListener("input", (e) => (project.electronics.rail_v = Number(e.target.value) || 3.3));

    const imp = document.createElement("div");
    imp.className = "field-card";
    imp.innerHTML = `
      <h4>SPICE (.lib / .cir)</h4>
      <div class="field-row"><label><span>ID</span></label><input type="text" id="impId" placeholder="user.my_tia" /></div>
      <div class="field-row"><label><span>Vendor</span></label><input type="text" id="impVendor" placeholder="TI / Analog Devices" /></div>
      <input type="file" id="impFile" accept=".lib,.cir,.sub,.mod,.sp,.txt" />
      <button id="btnImportSpice" class="btn">Import → library/user/</button>
      <div id="impStatus" class="small muted"></div>`;
    body.appendChild(imp);

    $("btnImportSpice").addEventListener("click", async () => {
      const file = $("impFile").files?.[0];
      const id = $("impId").value.trim();
      if (!file || !id) {
        $("impStatus").textContent = t("msgSelectLib");
        return;
      }
      try {
        const content = await file.text();
        const res = await fetch("/api/import-spice", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ id, vendor: $("impVendor").value.trim(), filename: file.name, content }),
        });
        const data = await res.json();
        if (!res.ok) throw new Error(data.error || "Import failed");
        appState.catalog = data.catalog;
        project.electronics.circuit_component_id = id;
        $("impStatus").textContent = `✓ '${id}'`;
        renderInspector();
      } catch (err) {
        $("impStatus").textContent = `${t("errWord")}: ${err.message}`;
      }
    });
    return;
  }

  if (selectedNode === "study") {
    $("inspectorTitle").textContent = t("titleStudy");
    const card = document.createElement("div");
    card.className = "field-card";
    card.innerHTML = `
      <h4>${t("nodeStudy")}</h4>
      <div class="field-row"><label><span>MCA Bins</span></label><input type="number" id="inpBins" min="16" max="128" step="4" value="${project.study.mca_bins}" /></div>`;
    body.appendChild(card);
    $("inpBins").addEventListener("input", (e) => (project.study.mca_bins = Number(e.target.value) || 48));
    return;
  }

  if (selectedNode === "catalog") {
    $("inspectorTitle").textContent = t("titleCatalog");
    for (const c of appState.catalog) {
      const card = document.createElement("div");
      card.className = "field-card";
      const sp = c.spice_subcircuits.slice(0, 3).map((s) => `${s.name}(${s.pins.join(",")})`).join("; ");
      const extra = c.spice_subcircuits.length > 3 ? ` +${c.spice_subcircuits.length - 3}` : "";
      card.innerHTML = `
        <h4>${c.id} <span class="node-tag">[${c.category}]</span></h4>
        <div class="small">${c.vendor} · ${c.part_number}</div>
        <div class="small muted tip-text">${c.description}</div>
        <div class="small muted tip-text">Curves: ${c.curve_names.join(", ") || "—"} | SPICE: ${sp || "—"}${extra}</div>`;
      body.appendChild(card);
    }
  }
}

// Strictly evaluates a positive finite 3D geometry dimension (mm) from a literal or
// project parameter. Never invents a fallback (such as 10) on invalid/non-finite input;
// returns null so callers can report "invalid value" instead of drawing an invented shape.
function evalSimpleParam(expr, params = project?.parameters) {
  const r = strictProjectNumber(expr, params);
  return r && Number.isFinite(r.value) && r.value > 0 && r.value <= 1e6 ? r.value : null;
}

function collectInvalidGeometryDims(proj = project) {
  const bad = [];
  if (!proj || !Array.isArray(proj.geometry)) return bad;
  const params = proj.parameters;
  const check = (nodeId, field, expr) => {
    if (evalSimpleParam(expr, params) == null) {
      const ref = String(expr ?? "").trim();
      const showRef = ref
        && params
        && Object.prototype.hasOwnProperty.call(params, ref)
        && !/infinity|nan/i.test(ref);
      bad.push(showRef ? `${nodeId}.${field} (${ref})` : `${nodeId}.${field}`);
    }
  };
  for (const g of proj.geometry) {
    const id = String(g?.id || g?.role || "geometry");
    const sh = g?.shape;
    if (!sh) continue;
    if (sh.kind === "box") {
      check(id, "x_mm", sh.x_mm);
      check(id, "y_mm", sh.y_mm);
      check(id, "z_mm", sh.z_mm);
    } else if (sh.kind === "cylinder") {
      check(id, "radius_mm", sh.radius_mm);
      check(id, "length_mm", sh.length_mm);
    } else if (sh.kind === "hex-prism") {
      check(id, "across_flats_mm", sh.across_flats_mm);
      check(id, "length_mm", sh.length_mm);
    }
  }
  return bad;
}

function getInvalidGeometryParamMsg(proj = project, lang = currentLang) {
  const bad = collectInvalidGeometryDims(proj);
  if (!bad.length) return null;
  const list = bad.map(escapeHtml).join(", ");
  return lang === "tr"
    ? `⚠ 3B Geometri: geçersiz değer (${list}) — sonlu ve pozitif bir boyut (mm) girin.`
    : `⚠ 3D Geometry: invalid value (${list}) — enter a finite positive dimension (mm).`;
}

function refreshGeometryParamWarning() {
  const el = $("geo3dWarn");
  if (!el) return;
  const msg = getInvalidGeometryParamMsg();
  if (!msg) {
    el.classList.add("hidden");
    el.innerHTML = "";
  } else {
    el.classList.remove("hidden");
    el.innerHTML = msg;
  }
}

function drawWatermark(ctx, w, h) {
  if (!showPlotWatermarks || suppressWatermarkForExport) return;
  ctx.save();
  ctx.font = "600 10px system-ui, -apple-system, sans-serif";
  ctx.fillStyle = "rgba(125, 211, 252, 0.28)";
  ctx.textAlign = "right";
  ctx.fillText(AUTHOR_SIGNATURE, w - 10, 14);
  ctx.restore();
}

function prepCanvas(canvas) {
  const dpr = window.devicePixelRatio || 1;
  const rect = canvas.getBoundingClientRect();
  const w = Math.max(260, Math.floor(rect.width));
  const h = Math.max(180, Math.floor(rect.height));
  if (canvas.width !== Math.floor(w * dpr) || canvas.height !== Math.floor(h * dpr)) {
    canvas.width = Math.floor(w * dpr);
    canvas.height = Math.floor(h * dpr);
  }
  const ctx = canvas.getContext("2d");
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);
  return { ctx, w, h };
}

function project3D(x, y, z, w, h, scale) {
  const cy = Math.cos(cam.yaw), sy = Math.sin(cam.yaw);
  const cp = Math.cos(cam.pitch), sp = Math.sin(cam.pitch);
  const x1 = x * cy - z * sy;
  const z1 = x * sy + z * cy;
  const y2 = y * cp - z1 * sp;
  const z2 = y * sp + z1 * cp;
  const fov = 420;
  const dist = 120 / cam.zoom;
  const persp = fov / Math.max(20, dist + z2);
  return [w * 0.5 + x1 * scale * persp / 6, h * 0.52 - y2 * scale * persp / 6];
}

function drawWireBox(ctx, cx, cy, cz, dx, dy, dz, w, h, scale, stroke, fill) {
  const hx = dx / 2, hy = dy / 2, hz = dz / 2;
  const pts = [
    [cx - hx, cy - hy, cz - hz], [cx + hx, cy - hy, cz - hz],
    [cx + hx, cy + hy, cz - hz], [cx - hx, cy + hy, cz - hz],
    [cx - hx, cy - hy, cz + hz], [cx + hx, cy - hy, cz + hz],
    [cx + hx, cy + hy, cz + hz], [cx - hx, cy + hy, cz + hz],
  ].map(([x, y, z]) => project3D(x, y, z, w, h, scale));
  const edges = [[0,1],[1,2],[2,3],[3,0],[4,5],[5,6],[6,7],[7,4],[0,4],[1,5],[2,6],[3,7]];
  const faces = [[0,1,2,3],[4,5,6,7],[0,1,5,4],[2,3,7,6]];
  ctx.fillStyle = fill;
  for (const f of faces) {
    ctx.beginPath();
    ctx.moveTo(pts[f[0]][0], pts[f[0]][1]);
    for (let i = 1; i < 4; i++) ctx.lineTo(pts[f[i]][0], pts[f[i]][1]);
    ctx.closePath();
    ctx.fill();
  }
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  for (const [a, b] of edges) {
    ctx.moveTo(pts[a][0], pts[a][1]);
    ctx.lineTo(pts[b][0], pts[b][1]);
  }
  ctx.stroke();
}

function drawWireCyl(ctx, cx, cy, cz, r, len, w, h, scale, stroke, segs = 24) {
  const edgeStep = segs > 8 ? 4 : 1;
  const hz = len / 2;
  const ring = (zOff) => Array.from({ length: segs }, (_, i) => {
    const a = (i / segs) * Math.PI * 2;
    return project3D(cx + r * Math.cos(a), cy + r * Math.sin(a), cz + zOff, w, h, scale);
  });
  const f = ring(-hz), b = ring(hz);
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1.4;
  for (const rPts of [f, b]) {
    ctx.beginPath();
    rPts.forEach((p, i) => (i === 0 ? ctx.moveTo(p[0], p[1]) : ctx.lineTo(p[0], p[1])));
    ctx.closePath();
    ctx.stroke();
  }
  ctx.beginPath();
  for (let i = 0; i < segs; i += edgeStep) {
    ctx.moveTo(f[i][0], f[i][1]);
    ctx.lineTo(b[i][0], b[i][1]);
  }
  ctx.stroke();
}

function project3DDepth(x, y, z, w, h, scale) {
  const cy = Math.cos(cam.yaw), sy = Math.sin(cam.yaw), cp = Math.cos(cam.pitch), sp = Math.sin(cam.pitch);
  const x1 = x * cy - z * sy, z1 = x * sy + z * cy, y2 = y * cp - z1 * sp, z2 = y * sp + z1 * cp;
  const persp = 420 / Math.max(20, 120 / cam.zoom + z2);
  return [w * 0.5 + x1 * scale * persp / 6, h * 0.52 - y2 * scale * persp / 6, z2];
}

function drawStlWireframe(ctx, px, py, pz, triangles, w, h, scale, stroke, fill) {
  let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, minZ = Infinity, maxZ = -Infinity;
  for (const tr of triangles) for (const v of [tr.v0, tr.v1, tr.v2]) {
    if (v[0] < minX) minX = v[0]; if (v[0] > maxX) maxX = v[0];
    if (v[1] < minY) minY = v[1]; if (v[1] > maxY) maxY = v[1];
    if (v[2] < minZ) minZ = v[2]; if (v[2] > maxZ) maxZ = v[2];
  }
  const cx = 0.5 * (minX + maxX), cy = 0.5 * (minY + maxY), cz = 0.5 * (minZ + maxZ);
  if (!solid3dMode) {
    ctx.fillStyle = fill; ctx.strokeStyle = stroke; ctx.lineWidth = 1.0;
    for (const tr of triangles) {
      const p0 = project3D(px + tr.v0[0] - cx, py + tr.v0[1] - cy, pz + tr.v0[2] - cz, w, h, scale);
      const p1 = project3D(px + tr.v1[0] - cx, py + tr.v1[1] - cy, pz + tr.v1[2] - cz, w, h, scale);
      const p2 = project3D(px + tr.v2[0] - cx, py + tr.v2[1] - cy, pz + tr.v2[2] - cz, w, h, scale);
      ctx.beginPath(); ctx.moveTo(p0[0], p0[1]); ctx.lineTo(p1[0], p1[1]); ctx.lineTo(p2[0], p2[1]); ctx.closePath(); ctx.fill(); ctx.stroke();
    }
    return;
  }
  const lx = 0.42, ly = 0.65, lz = -0.63;
  const faces = triangles.map((tr) => {
    const a = [px + tr.v0[0] - cx, py + tr.v0[1] - cy, pz + tr.v0[2] - cz];
    const b = [px + tr.v1[0] - cx, py + tr.v1[1] - cy, pz + tr.v1[2] - cz];
    const c = [px + tr.v2[0] - cx, py + tr.v2[1] - cy, pz + tr.v2[2] - cz];
    const e1 = [b[0]-a[0], b[1]-a[1], b[2]-a[2]], e2 = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
    const nx = e1[1]*e2[2] - e1[2]*e2[1], ny = e1[2]*e2[0] - e1[0]*e2[2], nz = e1[0]*e2[1] - e1[1]*e2[0];
    const shade = 0.28 + 0.72 * Math.abs((nx*lx + ny*ly + nz*lz) / (Math.hypot(nx, ny, nz) || 1));
    const p0 = project3DDepth(a[0], a[1], a[2], w, h, scale);
    const p1 = project3DDepth(b[0], b[1], b[2], w, h, scale);
    const p2 = project3DDepth(c[0], c[1], c[2], w, h, scale);
    return { p0, p1, p2, depth: (p0[2] + p1[2] + p2[2]) / 3, shade };
  }).sort((u, v) => v.depth - u.depth);
  ctx.lineWidth = 0.55;
  for (const f of faces) {
    ctx.fillStyle = `rgba(${Math.round(28 + 56*f.shade)}, ${Math.round(105 + 115*f.shade)}, ${Math.round(160 + 92*f.shade)}, 0.58)`;
    ctx.strokeStyle = `rgba(125, 211, 252, ${0.15 + 0.25*f.shade})`;
    ctx.beginPath(); ctx.moveTo(f.p0[0], f.p0[1]); ctx.lineTo(f.p1[0], f.p1[1]); ctx.lineTo(f.p2[0], f.p2[1]); ctx.closePath(); ctx.fill(); ctx.stroke();
  }
}

function draw3D() {
  const canvas = $("canvas3d");
  if (!canvas || !project) return;
  refreshGeometryParamWarning();
  if (window.dfCad3d?.isWebGL?.()) {
    const ok = window.dfCad3d.renderScene({
      project,
      cadMeshCache,
      tracks: lastRun?.tracks || [],
      cam,
      solid3dMode,
      evalParam: evalSimpleParam,
    });
    if (ok) return;
  }
  const { ctx, w, h } = prepCanvas(canvas);
  const activeTree = window.dfCad3d?.getActiveTreeData?.();
  if (activeTree?.vertices?.length && activeTree?.triangles?.length) {
    const verts = activeTree.vertices;
    const tris = activeTree.triangles
      .filter(([a, b, c]) => verts[a] && verts[b] && verts[c])
      .map(([a, b, c]) => ({ v0: verts[a], v1: verts[b], v2: verts[c] }));
    if (tris.length > 0) {
      let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity, minZ = Infinity, maxZ = -Infinity;
      for (const v of verts) {
        if (v[0] < minX) minX = v[0]; if (v[0] > maxX) maxX = v[0];
        if (v[1] < minY) minY = v[1]; if (v[1] > maxY) maxY = v[1];
        if (v[2] < minZ) minZ = v[2]; if (v[2] > maxZ) maxZ = v[2];
      }
      const span = Math.max(maxX - minX, maxY - minY, maxZ - minZ, 8);
      const scale = 145 / span;
      const o = project3D(0, 0, 0, w, h, scale);
      const axLen = span * 0.65;
      ctx.font = "11px monospace";
      for (const ax of [
        { to: [axLen, 0, 0], col: "#ef4444", lbl: "X" },
        { to: [0, axLen, 0], col: "#22c55e", lbl: "Y" },
        { to: [0, 0, axLen], col: "#38bdf8", lbl: "Z" },
      ]) {
        const p = project3D(ax.to[0], ax.to[1], ax.to[2], w, h, scale);
        ctx.strokeStyle = ax.col;
        ctx.lineWidth = 1.2;
        ctx.beginPath(); ctx.moveTo(o[0], o[1]); ctx.lineTo(p[0], p[1]); ctx.stroke();
        ctx.fillStyle = ax.col;
        ctx.fillText(ax.lbl, p[0] + 4, p[1] + 3);
      }
      drawStlWireframe(ctx, 0, 0, 0, tris, w, h, scale, "rgba(56, 189, 248, 0.9)", "rgba(56, 189, 248, 0.22)");
      drawWatermark(ctx, w, h);
      return;
    }
  }

  const scintNode = project.geometry.find((g) => g.role === "scintillator") || project.geometry[0];
  let zLen = 20;
  if (scintNode?.shape.kind === "cylinder" || scintNode?.shape.kind === "hex-prism") {
    const v = evalSimpleParam(scintNode.shape.length_mm);
    if (v != null) zLen = v;
  } else if (scintNode?.shape.kind === "external-cad") {
    const cached = cadMeshCache.get(`${scintNode.shape.path}|${scintNode.shape.unit || "mm"}`);
    zLen = cached ? Math.max(...cached.summary.size_mm) : 20;
  } else if (scintNode?.shape) {
    const v = evalSimpleParam(scintNode.shape.z_mm);
    if (v != null) zLen = v;
  }
  const maxDim = Math.max(zLen, 12);
  const scale = 135 / maxDim;

  const o = project3D(0, 0, 0, w, h, scale);
  const axLen = maxDim * 0.7;
  const axes = [
    { to: [axLen, 0, 0], col: "#ef4444", lbl: "X" },
    { to: [0, axLen, 0], col: "#22c55e", lbl: "Y" },
    { to: [0, 0, axLen], col: "#38bdf8", lbl: "Z (Beam)" },
  ];
  ctx.font = "11px monospace";
  for (const ax of axes) {
    const p = project3D(ax.to[0], ax.to[1], ax.to[2], w, h, scale);
    ctx.strokeStyle = ax.col;
    ctx.lineWidth = 1.2;
    ctx.beginPath();
    ctx.moveTo(o[0], o[1]);
    ctx.lineTo(p[0], p[1]);
    ctx.stroke();
    ctx.fillStyle = ax.col;
    ctx.fillText(ax.lbl, p[0] + 4, p[1] + 3);
  }

  const SHIELD_COLORS = {
    Pb: ["rgba(148, 163, 184, 0.92)", "rgba(100, 116, 139, 0.30)"],
    W: ["rgba(129, 140, 248, 0.92)", "rgba(99, 102, 241, 0.28)"],
    Cu: ["rgba(251, 146, 60, 0.92)", "rgba(234, 88, 12, 0.24)"],
    Al: ["rgba(226, 232, 240, 0.88)", "rgba(203, 213, 225, 0.20)"],
    Fe: ["rgba(156, 163, 175, 0.90)", "rgba(107, 114, 128, 0.24)"],
    HDPE: ["rgba(45, 212, 191, 0.88)", "rgba(20, 184, 166, 0.18)"],
    Water: ["rgba(56, 189, 248, 0.85)", "rgba(14, 165, 233, 0.16)"],
    Concrete: ["rgba(214, 211, 209, 0.85)", "rgba(168, 162, 158, 0.22)"],
  };
  const shields = Array.isArray(project.shielding_layers) ? project.shielding_layers : [];
  let shieldCursorZ = -zLen * 0.5 - 2.0;
  const slabSpan = Math.max(8, zLen * 0.45);
  for (let si = shields.length - 1; si >= 0; si--) {
    const lay = shields[si];
    const thick = Math.max(0.6, Math.min(Number(lay.thickness_mm) || 0, maxDim * 0.6));
    const zMid = shieldCursorZ - thick * 0.5;
    const [stCol, flCol] = SHIELD_COLORS[lay.material] || SHIELD_COLORS.Pb;
    drawWireBox(ctx, 0, 0, zMid, slabSpan, slabSpan, thick, w, h, scale, stCol, flCol);
    if (lay.aperture_mm && lay.aperture_mm > 0) {
      const rAp = Math.min(lay.aperture_mm * 0.5, slabSpan * 0.48);
      ctx.save();
      ctx.strokeStyle = "#fde047";
      ctx.lineWidth = 1.5;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      for (let k = 0; k <= 24; k++) {
        const ang = (k / 24) * Math.PI * 2;
        const pt = project3D(rAp * Math.cos(ang), rAp * Math.sin(ang), zMid - thick * 0.5, w, h, scale);
        if (k === 0) ctx.moveTo(pt[0], pt[1]); else ctx.lineTo(pt[0], pt[1]);
      }
      ctx.stroke();
      ctx.restore();
    }
    const lblPt = project3D(slabSpan * 0.55, -slabSpan * 0.45, zMid, w, h, scale);
    ctx.fillStyle = stCol;
    ctx.font = "10px monospace";
    ctx.fillText(`${lay.material} ${Number(lay.thickness_mm).toFixed(1)}mm${lay.aperture_mm ? ` Ø${lay.aperture_mm}` : ""}`, lblPt[0] + 4, lblPt[1]);
    shieldCursorZ -= thick + 1.0;
  }
  const bStart = project3D(0, 0, shieldCursorZ - 8, w, h, scale);
  const bEnd = project3D(0, 0, -zLen * 0.5 - 1, w, h, scale);
  ctx.strokeStyle = "#fde047";
  ctx.lineWidth = 2.2;
  ctx.beginPath();
  ctx.moveTo(bStart[0], bStart[1]);
  ctx.lineTo(bEnd[0], bEnd[1]);
  ctx.stroke();

  for (const g of project.geometry) {
    const [px, py, pz] = g.position_mm || [0, 0, 0];
    const isScint = g.role === "scintillator";
    const stroke = isScint ? "rgba(56, 189, 248, 0.9)" : "rgba(245, 158, 11, 0.9)";
    const fill = isScint ? "rgba(56, 189, 248, 0.08)" : "rgba(245, 158, 11, 0.16)";
    if (g.shape.kind === "cylinder") {
      const r = evalSimpleParam(g.shape.radius_mm);
      const len = evalSimpleParam(g.shape.length_mm);
      if (r != null && len != null) drawWireCyl(ctx, px, py, pz, r, len, w, h, scale, stroke);
    } else if (g.shape.kind === "hex-prism") {
      const af = evalSimpleParam(g.shape.across_flats_mm);
      const len = evalSimpleParam(g.shape.length_mm);
      if (af != null && len != null) drawWireCyl(ctx, px, py, pz, af / Math.sqrt(3), len, w, h, scale, stroke, 6);
    } else if (g.shape.kind === "box") {
      const dx = evalSimpleParam(g.shape.x_mm);
      const dy = evalSimpleParam(g.shape.y_mm);
      const dz = evalSimpleParam(g.shape.z_mm);
      if (dx != null && dy != null && dz != null) drawWireBox(ctx, px, py, pz, dx, dy, dz, w, h, scale, stroke, fill);
    } else if (g.shape.kind === "external-cad") {
      const cached = cadMeshCache.get(`${g.shape.path}|${g.shape.unit || "mm"}`);
      if (cached && cached.triangles.length > 0) {
        drawStlWireframe(ctx, px, py, pz, cached.triangles, w, h, scale, stroke, fill);
      }
    }
  }

  const invalidGeo = collectInvalidGeometryDims(project);
  if (invalidGeo.length) {
    ctx.save();
    ctx.fillStyle = "#fbbf24";
    ctx.font = "bold 12px monospace";
    ctx.fillText(
      currentLang === "tr"
        ? `⚠ Geçersiz değer: ${invalidGeo.join(", ")}`
        : `⚠ Invalid value: ${invalidGeo.join(", ")}`,
      12,
      20
    );
    ctx.restore();
  }

  const tracks = lastRun?.tracks || [];
  for (const tr of tracks) {
    const pts = tr.points || [];
    for (let i = 1; i < pts.length; i++) {
      const a = pts[i - 1], b = pts[i];
      const p1 = project3D(a[0], a[1], a[2], w, h, scale);
      const p2 = project3D(b[0], b[1], b[2], w, h, scale);
      const pdg = b[3];
      ctx.strokeStyle = pdg === 22 ? "#38bdf8" : pdg === 11 ? "#f59e0b" : pdg === -11 ? "#ec4899" : "#4ade80";
      ctx.lineWidth = pdg === 22 ? 1.5 : 1.8;
      ctx.beginPath();
      ctx.moveTo(p1[0], p1[1]);
      ctx.lineTo(p2[0], p2[1]);
      ctx.stroke();
    }
  }
  drawWatermark(ctx, w, h);
}


// Shared Heckbert (1-2-5 x 10^n) nice-tick scale for all 2D plots
function niceNum(range, round) {
  const r = Math.max(1e-12, Math.abs(range));
  const exp = Math.floor(Math.log10(r));
  const frac = r / Math.pow(10, exp);
  let nf;
  if (round) {
    if (frac < 1.5) nf = 1;
    else if (frac < 3) nf = 2;
    else if (frac < 7) nf = 5;
    else nf = 10;
  } else {
    if (frac <= 1) nf = 1;
    else if (frac <= 2) nf = 2;
    else if (frac <= 5) nf = 5;
    else nf = 10;
  }
  return nf * Math.pow(10, exp);
}

function niceScale(minVal, maxVal, maxTicks = 6) {
  const mt = Math.max(2, Math.min(12, maxTicks));
  let lo = Math.min(minVal, maxVal), hi = Math.max(minVal, maxVal);
  if (Math.abs(hi - lo) < 1e-12) {
    const pad = Math.abs(lo) > 1e-9 ? Math.abs(lo) * 0.5 : 1;
    lo -= pad; hi += pad;
  }
  const step = niceNum((hi - lo) / (mt - 1), true);
  const niceMin = Math.floor(lo / step) * step;
  const niceMax = Math.ceil(hi / step) * step;
  const eps = step * 1e-6;
  const ticks = [];
  for (let k = 0; k <= 32; k++) {
    const v = niceMin + k * step;
    if (v > niceMax + eps) break;
    ticks.push(Math.abs(v) < eps ? 0 : v);
  }
  const inner = ticks.filter((v) => v >= lo - eps && v <= hi + eps);
  return { niceMin, niceMax, step, ticks, inner };
}

function formatNiceTick(v, step) {
  if (Math.abs(v) < 1e-12) return "0";
  const dec = step >= 1 ? 0 : Math.min(4, Math.max(0, Math.ceil(-Math.log10(step) - 1e-9)));
  return Number(v.toFixed(dec)).toString();
}

function drawNiceXAxis(ctx, pad, plotW, plotH, dMin, dMax, unit, maxTicks = 6) {
  const sc = niceScale(dMin, dMax, maxTicks);
  const span = Math.max(1e-12, dMax - dMin);
  const yBase = pad.top + plotH;
  ctx.save();
  ctx.font = "11px monospace";
  ctx.fillStyle = "#94a3b8";
  ctx.strokeStyle = "rgba(148, 163, 184, 0.16)";
  ctx.lineWidth = 1;
  for (const tv of sc.inner) {
    const x = pad.left + ((tv - dMin) / span) * plotW;
    ctx.beginPath();
    ctx.moveTo(x, pad.top);
    ctx.lineTo(x, yBase + 3);
    ctx.stroke();
    ctx.textAlign = x < pad.left + 14 ? "left" : x > pad.left + plotW - 14 ? "right" : "center";
    ctx.fillText(formatNiceTick(tv, sc.step), x, yBase + 15);
  }
  if (unit) {
    ctx.fillStyle = "#cbd5e1";
    if (unit.length > 4) {
      ctx.textAlign = "center";
      ctx.fillText(unit, pad.left + plotW * 0.5, yBase + 27);
    } else {
      ctx.textAlign = "right";
      ctx.fillText(`[${unit}]`, pad.left + plotW + Math.min(28, pad.right - 2), yBase + 15);
    }
  }
  ctx.restore();
}

function drawNiceYAxis(ctx, pad, plotW, plotH, dMin, dMax, unit, maxTicks = 5, color = "#94a3b8") {
  const sc = niceScale(dMin, dMax, maxTicks);
  const span = Math.max(1e-12, dMax - dMin);
  ctx.save();
  ctx.font = "11px monospace";
  ctx.fillStyle = color;
  ctx.strokeStyle = "rgba(148, 163, 184, 0.14)";
  ctx.lineWidth = 1;
  ctx.textAlign = "right";
  for (const tv of sc.inner) {
    const y = pad.top + plotH - ((tv - dMin) / span) * plotH;
    ctx.beginPath();
    ctx.moveTo(pad.left - 3, y);
    ctx.lineTo(pad.left + plotW, y);
    ctx.stroke();
    ctx.fillText(formatNiceTick(tv, sc.step), pad.left - 6, y + 4);
  }
  if (unit) {
    ctx.fillStyle = "#cbd5e1";
    ctx.textAlign = "left";
    ctx.fillText(unit, pad.left, Math.max(11, pad.top - 6));
  }
  ctx.restore();
}

function drawGrid(ctx, pad, plotW, plotH) {
  ctx.strokeStyle = "rgba(148, 163, 184, 0.14)";
  ctx.lineWidth = 1;
  for (let i = 0; i <= 4; i++) {
    const y = pad.top + (plotH * i) / 4;
    ctx.beginPath();
    ctx.moveTo(pad.left, y);
    ctx.lineTo(pad.left + plotW, y);
    ctx.stroke();
  }
  for (let i = 0; i <= 5; i++) {
    const x = pad.left + (plotW * i) / 5;
    ctx.beginPath();
    ctx.moveTo(x, pad.top);
    ctx.lineTo(x, pad.top + plotH);
    ctx.stroke();
  }
}

function drawSpicePlot() {
  const canvas = $("canvasSpice");
  if (!canvas || !lastRun?.report?.sample_waveform) return;
  const wf = lastRun.report.sample_waveform;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 58, right: 54, top: 20, bottom: 28 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  drawGrid(ctx, pad, plotW, plotH);

  if (!wf.t_ns || wf.t_ns.length < 2) { drawWatermark(ctx, w, h); return; }
  const tMax = Math.max(1, wf.t_ns[wf.t_ns.length - 1]);
  const vAbsMax = Math.max(10, ...wf.voltage_mv.map((v) => Math.abs(v)), wf.rail_v * 1000 * 1.05);
  const iMax = Math.max(1, ...wf.current_ua.map((i) => Math.abs(i))) * 1.12;

  const railY = pad.top + plotH - ((wf.rail_v * 1000) / vAbsMax) * plotH;
  ctx.save();
  ctx.strokeStyle = "rgba(239, 68, 68, 0.85)";
  ctx.setLineDash([5, 4]);
  ctx.beginPath();
  ctx.moveTo(pad.left, railY);
  ctx.lineTo(pad.left + plotW, railY);
  ctx.stroke();
  ctx.restore();

  ctx.save();
  ctx.strokeStyle = "#f59e0b";
  ctx.setLineDash([4, 3]);
  ctx.lineWidth = 1.6;
  ctx.beginPath();
  wf.t_ns.forEach((tv, idx) => {
    const x = pad.left + (tv / tMax) * plotW;
    const y = pad.top + plotH - (Math.abs(wf.current_ua[idx]) / iMax) * plotH;
    if (idx === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.stroke();
  ctx.restore();

  ctx.strokeStyle = "#38bdf8";
  ctx.lineWidth = 2.1;
  ctx.beginPath();
  wf.t_ns.forEach((tv, idx) => {
    const x = pad.left + (tv / tMax) * plotW;
    const y = pad.top + plotH - (Math.abs(wf.voltage_mv[idx]) / vAbsMax) * plotH;
    if (idx === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.stroke();

  ctx.font = "11px monospace";
  for (let i = 0; i <= 4; i++) {
    const vv = (vAbsMax * (4 - i)) / 4;
    const ii = (iMax * (4 - i)) / 4;
    const y = pad.top + (plotH * i) / 4 + 4;
    ctx.fillStyle = "#7dd3fc";
    ctx.fillText(`${vv.toFixed(0)} mV`, 4, y);
    ctx.fillStyle = "#fbbf24";
    ctx.fillText(`${ii.toFixed(0)} µA`, w - 50, y);
  }
  ctx.fillStyle = "#94a3b8";
  drawNiceXAxis(ctx, pad, plotW, plotH, 0, tMax, "ns", 6);
  drawWatermark(ctx, w, h);
}

function mapYVal(v, yMax, logMode, padTop, plotH) {
  if (!logMode) return padTop + plotH - (Math.max(0, v) / yMax) * plotH;
  const logMax = Math.log10(Math.max(10, yMax));
  const lv = v > 0 ? Math.log10(Math.max(1, v)) : 0;
  return padTop + plotH - (Math.min(lv, logMax) / logMax) * plotH;
}

function drawMcaPlot() {
  const canvas = $("canvasMca");
  if (!canvas || !lastRun?.report?.analysis?.mca) return;
  const mca = lastRun.report.analysis.mca;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 50, right: 16, top: 20, bottom: 28 };
  const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
  drawGrid(ctx, pad, plotW, plotH);
  const n = mca.counts.length;
  if (n === 0) { drawWatermark(ctx, w, h); return; }

  const simSeries = lastExpCompare ? lastExpCompare.scaled_sim_counts : mca.counts;
  const expSeries = lastExpCompare ? lastExpCompare.aligned_exp_counts : [];
  const sc = lastExpCompare ? lastExpCompare.scale_factor : 1.0;
  const fitSeries = (mca.fit_curve || []).map((v) => v * sc);
  const histMax = runHistory.filter((h) => selectedHistoryIds.has(h.id)).reduce((mx, h) => Math.max(mx, ...(h.mca.counts || [0])), 0);
  const yMax = Math.max(1, histMax, ...simSeries, ...fitSeries, ...expSeries) * 1.15;
  const barW = plotW / n;

  ctx.fillStyle = "rgba(56, 189, 248, 0.52)";
  for (let i = 0; i < n; i++) {
    const y = mapYVal(simSeries[i], yMax, mcaLogScale, pad.top, plotH);
    ctx.fillRect(pad.left + i * barW + 0.5, y, Math.max(1, barW - 1), Math.max(0, pad.top + plotH - y));
  }
  if (mca.fit && fitSeries.length === n) {
    ctx.strokeStyle = "#f59e0b"; ctx.lineWidth = 2.2; ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const x = pad.left + (i + 0.5) * barW, y = mapYVal(fitSeries[i], yMax, mcaLogScale, pad.top, plotH);
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    }
    ctx.stroke();
  }
  if (expSeries.length === n) {
    ctx.strokeStyle = "#f472b6"; ctx.fillStyle = "#f472b6"; ctx.lineWidth = 1.6; ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const x = pad.left + (i + 0.5) * barW, y = mapYVal(expSeries[i], yMax, mcaLogScale, pad.top, plotH);
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    }
    ctx.stroke();
    for (let i = 0; i < n; i++) {
      const x = pad.left + (i + 0.5) * barW, y = mapYVal(expSeries[i], yMax, mcaLogScale, pad.top, plotH);
      ctx.beginPath(); ctx.arc(x, y, 2.6, 0, Math.PI * 2); ctx.fill();
    }
  }
  ctx.fillStyle = "#94a3b8"; ctx.font = "11px monospace";
  for (let i = 0; i <= 4; i++) {
    const val = mcaLogScale ? Math.pow(10, (Math.log10(Math.max(10, yMax)) * (4 - i)) / 4) : (yMax * (4 - i)) / 4;
    ctx.fillText(Math.round(val).toString(), 6, pad.top + (plotH * i) / 4 + 4);
  }
  const an = lastRun.report.analysis;
  const xUnit = mcaKevMode ? "keV" : "mV";
  const xMinMv = mca.bin_centers_mv[0], xMaxMv = mca.bin_centers_mv[n - 1];
  const xMin = mcaKevMode ? mvToCalibratedKev(xMinMv, an) : xMinMv;
  const xMax = mcaKevMode ? mvToCalibratedKev(xMaxMv, an) : xMaxMv;

  // ROI shading + linear Compton continuum baseline from Spectroscopy Toolkit
  if (lastSpecAnalyze?.roi_mda) {
    const rm = lastSpecAnalyze.roi_mda;
    const bx0 = pad.left + rm.start_bin * barW;
    const bx1 = pad.left + (rm.end_bin + 1) * barW;
    ctx.save();
    ctx.fillStyle = "rgba(250, 204, 21, 0.13)";
    ctx.fillRect(bx0, pad.top, Math.max(2, bx1 - bx0), plotH);
    ctx.strokeStyle = "rgba(250, 204, 21, 0.72)";
    ctx.setLineDash([4, 3]);
    ctx.beginPath();
    ctx.moveTo(bx0, pad.top); ctx.lineTo(bx0, pad.top + plotH);
    ctx.moveTo(bx1, pad.top); ctx.lineTo(bx1, pad.top + plotH);
    ctx.stroke();
    if (Array.isArray(rm.continuum_line) && rm.continuum_line.length >= 2) {
      ctx.setLineDash([]);
      ctx.strokeStyle = "#facc15";
      ctx.lineWidth = 2.0;
      ctx.beginPath();
      rm.continuum_line.forEach(([mv, bc], idx) => {
        const px = pad.left + ((mv - xMinMv) / Math.max(1e-9, xMaxMv - xMinMv)) * plotW;
        const py = mapYVal(bc * sc, yMax, mcaLogScale, pad.top, plotH);
        if (idx === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
      });
      ctx.stroke();
    }
    ctx.restore();
  }

  // Net background-subtracted spectrum overlay + Poisson error bars
  if (lastSpecAnalyze?.background?.net_counts?.length === n) {
    const bg = lastSpecAnalyze.background;
    ctx.save();
    ctx.strokeStyle = "#10b981";
    ctx.lineWidth = 1.9;
    ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const px = pad.left + (i + 0.5) * barW;
      const py = mapYVal(Math.max(0, bg.net_counts[i]), yMax, mcaLogScale, pad.top, plotH);
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    }
    ctx.stroke();
    ctx.strokeStyle = "rgba(16, 185, 129, 0.65)";
    ctx.lineWidth = 1.1;
    for (let i = 0; i < n; i++) {
      const px = pad.left + (i + 0.5) * barW;
      const cVal = Math.max(0, bg.net_counts[i]);
      const sig = bg.net_uncertainties[i] || 0;
      const yLo = mapYVal(Math.max(0, cVal - sig), yMax, mcaLogScale, pad.top, plotH);
      const yHi = mapYVal(cVal + sig, yMax, mcaLogScale, pad.top, plotH);
      ctx.beginPath(); ctx.moveTo(px, yLo); ctx.lineTo(px, yHi); ctx.stroke();
    }
    ctx.restore();
  }
  if (baselineRunBeforeCalib?.report?.analysis?.mca?.counts?.length) {
    const bm = baselineRunBeforeCalib.report.analysis.mca;
    ctx.save();
    ctx.strokeStyle = "#c084fc";
    ctx.lineWidth = 1.6;
    ctx.setLineDash([5, 4]);
    ctx.beginPath();
    bm.counts.forEach((cnt, idx) => {
      const xv = bm.bin_centers_mv[idx];
      const x = pad.left + ((xv - xMinMv) / Math.max(1e-9, xMaxMv - xMinMv)) * plotW;
      const y = mapYVal(cnt, yMax, mcaLogScale, pad.top, plotH);
      if (idx === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    });
    ctx.stroke();
    ctx.restore();
  }

  // Multi-Run A/B/C Overlay curves from session Run History
  for (const h of runHistory) {
    if (!selectedHistoryIds.has(h.id) || !h.mca?.counts?.length) continue;
    ctx.save();
    ctx.strokeStyle = h.color;
    ctx.lineWidth = 2.0;
    ctx.beginPath();
    let started = false;
    h.mca.counts.forEach((cnt, idx) => {
      const xVal = mcaKevMode ? h.mca.bin_centers_mv[idx] * h.kevPerMv : h.mca.bin_centers_mv[idx];
      if (xVal < xMin || xVal > xMax) return;
      const x = pad.left + ((xVal - xMin) / Math.max(1e-9, xMax - xMin)) * plotW;
      const y = mapYVal(cnt, yMax, mcaLogScale, pad.top, plotH);
      if (!started) { ctx.moveTo(x, y); started = true; } else { ctx.lineTo(x, y); }
    });
    ctx.stroke();
    ctx.restore();
  }

    // Automatic spectroscopic feature markers (Photopeak, Compton Edge E_C, Backscatter E_bs)
  if (($("chkMcaMarkers")?.checked ?? true) && Array.isArray(an.spectral_markers)) {
    const markers = an.spectral_markers.filter((m) => m.position_mv >= xMinMv && m.position_mv <= xMaxMv * 1.02);
    markers.sort((a, b) => a.position_mv - b.position_mv);
    ctx.save();
    ctx.font = "10px monospace";
    let lastRightX = -999;
    let staggerRow = 0;
    for (const mk of markers) {
      const px = pad.left + ((mk.position_mv - xMinMv) / Math.max(1e-9, xMaxMv - xMinMv)) * plotW;
      const col = mk.kind === "photopeak" || mk.kind === "mip" ? "#34d399" : mk.kind === "sum-peak" ? "#f59e0b" : mk.kind === "compton-edge" ? "#38bdf8" : "#c084fc";
      ctx.strokeStyle = col;
      ctx.lineWidth = 1.3;
      ctx.setLineDash(mk.kind === "photopeak" ? [5, 3] : [3, 3]);
      ctx.beginPath();
      ctx.moveTo(px, pad.top + 4);
      ctx.lineTo(px, pad.top + plotH);
      ctx.stroke();

      const shortLbl = mk.kind === "compton-edge"
        ? `E_C ${mk.energy_kev.toFixed(0)} keV`
        : mk.kind === "backscatter"
        ? `E_bs ${mk.energy_kev.toFixed(0)} keV`
        : mk.kind === "sum-peak"
        ? `2Eγ ${mk.energy_kev.toFixed(0)} keV`
        : mk.label.replace(/\s*\(.*\)/, ` ${mk.energy_kev.toFixed(0)} keV`);
      const tw = ctx.measureText(shortLbl).width + 6;
      const lx = Math.max(pad.left + 2, Math.min(pad.left + plotW - tw - 2, px - tw * 0.5));
      if (lx < lastRightX + 4) {
        staggerRow = (staggerRow + 1) % 3;
      } else {
        staggerRow = 0;
      }
      lastRightX = Math.max(lastRightX, lx + tw);
      const ly = pad.top + 4 + staggerRow * 14;
      ctx.setLineDash([]);
      ctx.fillStyle = "rgba(11, 17, 27, 0.86)";
      ctx.fillRect(lx, ly, tw, 12);
      ctx.strokeStyle = col;
      ctx.lineWidth = 1;
      ctx.strokeRect(lx, ly, tw, 12);
      ctx.fillStyle = col;
      ctx.textAlign = "left";
      ctx.textBaseline = "top";
      ctx.fillText(shortLbl, lx + 3, ly + 1);
    }
    ctx.restore();
  }

  drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, xUnit, 6);
  drawWatermark(ctx, w, h);
  drawMcaResiduals();
}

function drawMcaResiduals() {
  const box = $("expCompareBox"), canvas = $("canvasMcaResid");
  if (!box || !canvas) return;
  if (!lastExpCompare?.pull_residuals?.length) { box.classList.add("hidden"); return; }
  box.classList.remove("hidden");
  const pulls = lastExpCompare.pull_residuals;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 50, right: 16, top: 14, bottom: 18 };
  const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
  const pMax = Math.max(3.5, ...pulls.map(Math.abs)) * 1.1;
  const y0 = pad.top + plotH * 0.5;
  ctx.strokeStyle = "rgba(148,163,184,0.35)"; ctx.beginPath(); ctx.moveTo(pad.left, y0); ctx.lineTo(pad.left + plotW, y0); ctx.stroke();
  for (const sig of [-2, 2]) {
    const ys = y0 - (sig / pMax) * (plotH * 0.5);
    ctx.save(); ctx.setLineDash([4, 4]); ctx.strokeStyle = "rgba(244,114,182,0.35)";
    ctx.beginPath(); ctx.moveTo(pad.left, ys); ctx.lineTo(pad.left + plotW, ys); ctx.stroke(); ctx.restore();
  }
  const barW = plotW / pulls.length;
  for (let i = 0; i < pulls.length; i++) {
    const x = pad.left + (i + 0.5) * barW, y = y0 - (pulls[i] / pMax) * (plotH * 0.5);
    ctx.strokeStyle = Math.abs(pulls[i]) > 2.5 ? "#ef4444" : "#f472b6"; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.moveTo(x, y0); ctx.lineTo(x, y); ctx.stroke();
    ctx.fillStyle = ctx.strokeStyle; ctx.beginPath(); ctx.arc(x, y, 2.2, 0, Math.PI * 2); ctx.fill();
  }
  ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
  ctx.fillText(`+${pMax.toFixed(1)}σ`, 4, pad.top + 8);
  ctx.fillText(" 0.0σ", 4, y0 + 3);
  ctx.fillText(`-${pMax.toFixed(1)}σ`, 4, pad.top + plotH);
  ctx.fillText("Pull Residuals (O - E)/σ", pad.left + 6, pad.top + 9);
}

function drawFieldPlots() {
  if (!lastField) return;
  const ramo = lastField.ramo;

  const cLeft = $("canvasRamo");
  if (cLeft && ramo.times_ns.length >= 2) {
    const { ctx, w, h } = prepCanvas(cLeft);
    const pad = { left: 52, right: 16, top: 20, bottom: 26 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    drawGrid(ctx, pad, plotW, plotH);

    const tMax = Math.max(1, ramo.times_ns[ramo.times_ns.length - 1]);
    const iMax = Math.max(1e-3, ...ramo.i_electron_ua.map(Math.abs), ...ramo.i_hole_ua.map(Math.abs), ...ramo.i_total_ua.map(Math.abs)) * 1.15;

    const trace = (arr, col, width, dash = []) => {
      ctx.save();
      ctx.strokeStyle = col;
      ctx.lineWidth = width;
      ctx.setLineDash(dash);
      ctx.beginPath();
      ramo.times_ns.forEach((tv, idx) => {
        const x = pad.left + (tv / tMax) * plotW;
        const y = pad.top + plotH - (Math.abs(arr[idx]) / iMax) * plotH;
        if (idx === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.stroke();
      ctx.restore();
    };
    trace(ramo.i_electron_ua, "#38bdf8", 1.7, [4, 3]);
    trace(ramo.i_hole_ua, "#f59e0b", 1.7, [4, 3]);
    trace(ramo.i_total_ua, "#10b981", 2.2);

    ctx.fillStyle = "#94a3b8";
    ctx.font = "11px monospace";
    for (let i = 0; i <= 4; i++) ctx.fillText(`${((iMax * (4 - i)) / 4).toFixed(2)} µA`, 4, pad.top + (plotH * i) / 4 + 4);
    drawNiceXAxis(ctx, pad, plotW, plotH, 0, tMax, "ns", 6);
    drawWatermark(ctx, w, h);
  }

  const cRight = $("canvasFieldRight");
  if (!cRight) return;
  const { ctx, w, h } = prepCanvas(cRight);
  const pad = { left: 54, right: 44, top: 20, bottom: 26 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  drawGrid(ctx, pad, plotW, plotH);

  if (lastField.spice && lastField.spice.t_ns.length >= 2) {
    const sp = lastField.spice;
    $("fieldRightTitle").textContent = `SPICE TIA V_out(t) (${sp.engine_used})`;
    const tMax = Math.max(1, sp.t_ns[sp.t_ns.length - 1]);
    const vMax = Math.max(1, ...sp.voltage_mv.map(Math.abs)) * 1.15;
    ctx.strokeStyle = "#38bdf8";
    ctx.lineWidth = 2.1;
    ctx.beginPath();
    sp.t_ns.forEach((tv, idx) => {
      const x = pad.left + (tv / tMax) * plotW;
      const y = pad.top + plotH - (Math.abs(sp.voltage_mv[idx]) / vMax) * plotH;
      if (idx === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.stroke();
    ctx.fillStyle = "#7dd3fc";
    ctx.font = "11px monospace";
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, vMax, "mV", 5);
    ctx.fillStyle = "#94a3b8";
    drawNiceXAxis(ctx, pad, plotW, plotH, 0, tMax, "ns", 6);
  } else {
    $("fieldRightTitle").textContent = "COMSOL 6.x: |E_z(z)| [kV/cm] & Φ_w(z)";
    const zs = lastField.profile_z_um;
    const ezs = lastField.profile_ez_kv_cm.map(Math.abs);
    const phis = lastField.profile_phi_w;
    if (zs.length >= 2) {
      const zMax = Math.max(1, zs[zs.length - 1]);
      const eMax = Math.max(0.5, ...ezs) * 1.15;
      ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 2.0; ctx.beginPath();
      zs.forEach((z, idx) => { const x = pad.left + (z / zMax) * plotW, y = pad.top + plotH - (ezs[idx] / eMax) * plotH; if (idx === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y); });
      ctx.stroke();
      ctx.strokeStyle = "#ec4899"; ctx.lineWidth = 1.8; ctx.beginPath();
      zs.forEach((z, idx) => { const x = pad.left + (z / zMax) * plotW, y = pad.top + plotH - Math.max(0, Math.min(1, phis[idx])) * plotH; if (idx === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y); });
      ctx.stroke();
      ctx.font = "11px monospace";
      for (let i = 0; i <= 4; i++) {
        const y = pad.top + (plotH * i) / 4 + 4;
        ctx.fillStyle = "#7dd3fc"; ctx.fillText(`${((eMax * (4 - i)) / 4).toFixed(1)} kV`, 4, y);
        ctx.fillStyle = "#f472b6"; ctx.fillText(`${((4 - i) / 4).toFixed(2)}`, w - 36, y);
      }
      ctx.fillStyle = "#94a3b8";
      drawNiceXAxis(ctx, pad, plotW, plotH, 0, zMax, "µm", 6);
    }
  }
  drawWatermark(ctx, w, h);
}

function renderFieldResults() {
  if (!lastField) return;
  const r = lastField.ramo;
  const sp = lastField.spice;
  $("fieldMetrics").innerHTML = `
    <div class="metric-card"><span>${t("metricDrift")}</span><strong>e⁻ ${r.electron_collection_ns.toFixed(2)} ns · h⁺ ${r.hole_collection_ns.toFixed(2)} ns</strong><small>${lastField.material_name}</small></div>
    <div class="metric-card"><span>${t("metricRamo")}</span><strong>${r.integrated_charge_fc.toFixed(4)} fC</strong><small>qΔΦ_w: ${r.ramo_expected_charge_fc.toFixed(4)} fC (err ${r.ramo_relative_error_pct.toFixed(4)}%)</small></div>
    <div class="metric-card"><span>${t("metricGrid")}</span><strong>${Math.round(r.n_eh_pairs).toLocaleString()} e-h</strong><small>${lastField.grid_dims.join("×")} · sha=${lastField.grid_sha256}</small></div>
    <div class="metric-card"><span>${t("metricSpicePeak")}</span><strong>${sp ? sp.peak_voltage_mv.toFixed(2) + " mV" : t("optRamoOnly")}</strong><small>${sp ? `${sp.engine_used} · PWL err ${sp.pwl_charge_err_pct.toFixed(4)}%` : t("fieldDeckHint")}</small></div>`;
  $("fieldDeckPre").textContent = sp?.deck || t("fieldDeckHint");
  drawFieldPlots();
}

// Opening a tab starts an example run. If the user uploads a file or starts another run meanwhile,
// a late reply must not replace the newer result: only the last claimed run of a tab may draw.
const latestRun = {};
function claimRun(tab) {
  const n = (latestRun[tab] = (latestRun[tab] || 0) + 1);
  return () => latestRun[tab] === n;
}

async function runFieldSim(ramoOnlyPreview = false, uploadedPayload = null) {
  const btn = $("btnRunField");
  btn.disabled = true;
  btn.textContent = t("btnSolving");
  const isLatest = claimRun("field");
  try {
    const payload = uploadedPayload || {
      path: $("selFieldFile").value,
      edep_kev: Number($("inpFieldEdep").value) || 59.5,
      depth_um: Number($("inpFieldDepth").value) || 150,
      material: $("selFieldMat").value,
      rf_ohm: Number($("inpFieldRf").value) || 100000,
      spice: ramoOnlyPreview ? "none" : $("selFieldSpice").value,
    };
    const res = await fetch("/api/field-sim", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const data = await res.json();
    if (!isLatest()) return;
    if (!res.ok) throw new Error(data.error || "Field simulation failed");
    lastField = data;
    if (data.sample_field_files) {
      appState.sample_field_files = data.sample_field_files;
      populateFieldSelector(data.field_source);
    }
    renderFieldResults();
    setAdvisory(`✓ Shockley–Ramo '${data.field_source}' (err ${data.ramo.ramo_relative_error_pct.toFixed(4)}%${data.spice ? ` → ${data.spice.engine_used} V_peak=${data.spice.peak_voltage_mv.toFixed(2)} mV` : ""}).`);
  } catch (err) {
    if (!isLatest()) return;
    setAdvisory(`${tf("errOf", { what: t("lblField") })}: ${err.message}`, "err-text");
  } finally {
    btn.disabled = false;
    btn.textContent = t("btnRunField");
  }
}

function renderRunResults() {
  if (!lastRun?.report) return;
  const rep = lastRun.report;
  const a = rep.analysis;
  renderStages(rep.stages);

  $("runMeta").textContent = `${rep.resolved_lod} · ${rep.transport_backend} → ${rep.electronics_backend}`;

  if (rep.g4_summary) {
    $("g4MetaBar").textContent = `Geant4 11.2.2 · ${lastRun.tracks.length} 3D tracks · ROOT: ${rep.g4_summary.root_file_path}`;
  } else {
    $("g4MetaBar").textContent = t("g4Lod0Bar");
  }

  if (rep.spice_summary) {
    $("spiceMeta").textContent = `SPICE (${rep.spice_summary.engine_used}) · ${rep.spice_summary.anchors_simulated} anchors · PWL err ${rep.spice_summary.max_pwl_charge_err_pct.toFixed(4)}% · Clipped: ${rep.spice_summary.rail_clipped_events}`;
    $("spiceDeckPre").textContent = lastRun.spice_deck || "(deck unavailable)";
  } else {
    $("spiceMeta").textContent = `${rep.electronics_backend} · Noise ${a.baseline_noise_rms_mv.toFixed(3)} mV RMS`;
    $("spiceDeckPre").textContent = t("spiceLod0Deck");
  }

  const fit = a.mca.fit;
  const fitKev = fit ? mvToCalibratedKev(fit.mean_mv, a) : 0;
  const hasEnergyScale = Boolean(lastSpecAnalyze?.calibration) || a.energy_scale_kev_per_mv > 0;
  $("mcaMetrics").innerHTML = `
    <div class="metric-card"><span>${t("metricPeak")}</span><strong>${fit ? (mcaKevMode && hasEnergyScale ? fitKev.toFixed(1) + " keV" : fit.mean_mv.toFixed(1) + " mV") : "—"}</strong><small>${fit ? (hasEnergyScale ? `${fit.mean_mv.toFixed(1)} mV · ${fitKev.toFixed(1)} keV` : "± " + fit.mean_std_err_mv.toFixed(2) + " mV") : "—"}</small></div>
    <div class="metric-card"><span>${t("metricRes")}</span><strong>${fit ? fit.resolution_pct.toFixed(2) + "%" : "—"}</strong><small>${fit ? "FWHM " + fit.fwhm_mv.toFixed(1) + " mV · R²=" + fit.r_squared.toFixed(4) : "—"}</small></div>
    <div class="metric-card"><span>${t("metricEff")}</span><strong>${a.detected_fraction_pct.toFixed(1)}%</strong><small>PDE/QE: ${(a.effective_qe_or_pde * 100).toFixed(1)}%</small></div>
    <div class="metric-card"><span>${t("metricCharge")}</span><strong>${a.mean_charge_pc.toFixed(1)} pC</strong><small>Noise: ${a.baseline_noise_rms_mv.toFixed(3)} mV RMS</small></div>`;

  if (rep.advisories && rep.advisories.length > 0) {
    const hasSat = rep.advisories.some((x) => x.includes("Rail Saturation"));
    const fixBtn = hasSat ? ` <button id="btnQuickFixRf" class="btn small-btn">R_f = 150 Ω</button>` : "";
    setAdvisory(`<span class="warn-text">⚠ ${rep.advisories.join(" · ")}</span>${fixBtn}`);
    $("btnQuickFixRf")?.addEventListener("click", () => {
      if (project.parameters.R_f) project.parameters.R_f.expr = "150.0";
      renderInspector();
      runStudy();
    });
  } else {
    setAdvisory(`✓ ${rep.transport_backend} → ${rep.electronics_backend} · ${tf("msgEvents", { n: a.mca.total_counts })}`);
  }

  document.dispatchEvent(new CustomEvent("detforge:physics", { detail: rep.physics || null }));
  drawAllPlots();
}

function acceptRunResult(data) {
  lastRun = data;
  lastExpCompare = null;
  lastSpecAnalyze = null;
  if ($("specAnalyzeMetrics")) $("specAnalyzeMetrics").innerHTML = "";
  $("btnExpClear")?.classList.add("hidden");
  recordRunInHistory(data);
  renderRunResults();
}

// df-server (8787) runs studies as polled jobs; the legacy `df-studio serve` (7878)
// only has the synchronous /api/run. Detected once, on the first run.
let jobApiAvailable = null;
let activeJobId = null;
let runInFlight = false;
const JOB_POLL_MS = 400;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function detectJobApi() {
  if (jobApiAvailable !== null) return jobApiAvailable;
  try {
    const res = await fetch("/api/jobs");
    const data = res.ok ? await res.json() : null;
    jobApiAvailable = Array.isArray(data?.jobs);
  } catch {
    jobApiAvailable = false;
  }
  return jobApiAvailable;
}

async function readJson(res) {
  try {
    return await res.json();
  } catch {
    return {};
  }
}

function setRunProgress(fraction) {
  const bar = $("runProgress");
  if (fraction == null) {
    bar.hidden = true;
    $("runProgressFill").style.width = "0";
    return;
  }
  bar.hidden = false;
  $("runProgressFill").style.width = `${(Math.min(Math.max(fraction, 0), 1) * 100).toFixed(1)}%`;
}

function describeJob(job) {
  if (job.status === "queued") {
    return job.queue_position ? `Queued (#${job.queue_position} in line)...` : "Queued...";
  }
  if (job.cancel_requested) return "Cancelling — stopping at the next checkpoint...";
  const stage = job.progress?.stage || job.current_stage || "starting";
  let text = `Running ${stage} · stage ${Math.min(job.stages_done + 1, job.stages_total)}/${job.stages_total}`;
  const p = job.progress;
  if (p && p.total > 0) {
    text += ` · ${(p.fraction * 100).toFixed(0)}% (${p.done}/${p.total})`;
    if (p.eta_s != null) text += ` · ETA ${p.eta_s < 90 ? p.eta_s.toFixed(0) + " s" : (p.eta_s / 60).toFixed(1) + " min"}`;
  }
  return text;
}

function jobFraction(job) {
  if (!job.stages_total) return 0;
  return (job.stages_done + (job.progress?.fraction || 0)) / job.stages_total;
}

// Tells the Analysis tab (analysis.js) that a finished study or sweep was archived.
function announceArchive(runId) {
  if (runId) document.dispatchEvent(new CustomEvent("detforge:run-archived", { detail: { run_id: runId } }));
}

async function runStudyJob() {
  const qs = new URLSearchParams({ lod: $("selLod").value, spice: $("selSpice").value });
  const res = await fetch(`/api/run?${qs}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(project),
  });
  const sub = await readJson(res);
  if (res.status !== 202) throw apiError(sub, `Run submit failed (HTTP ${res.status})`);
  activeJobId = sub.job_id;
  setRunButton("cancel");
  setRunProgress(0);

  for (;;) {
    const r = await fetch(`/api/job/${sub.job_id}`);
    const job = await readJson(r);
    if (r.status === 404) throw new Error("Job record expired on the server before it could be read.");
    if (!r.ok) throw new Error(job.error || `Job poll failed (HTTP ${r.status})`);
    switch (job.status) {
      case "done":
        setRunProgress(1);
        acceptRunResult(job.result);
        announceArchive(job.result?.run_id);
        return;
      case "error":
        throw apiError({ error: job.error || "Study failed", kind: job.error_kind }, "Study failed");
      case "cancelled":
        setAdvisory(`${t("jobCancelled")} (job ${job.job_id}).`, "warn-text");
        return;
      default:
        if (job.cancel_requested) setRunButton("cancelling");
        setRunProgress(jobFraction(job));
        setAdvisory(describeJob(job));
    }
    await sleep(JOB_POLL_MS);
  }
}

async function runStudyLegacy() {
  const res = await fetch("/api/run", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      project,
      lod: $("selLod").value,
      spice: $("selSpice").value,
    }),
  });
  const data = await readJson(res);
  if (!res.ok) throw apiError(data, "Run failed");
  acceptRunResult(data);
}

function setRunButton(state) {
  const btn = $("btnRun");
  btn.classList.toggle("cancel", state === "cancel" || state === "cancelling");
  btn.disabled = state === "busy" || state === "cancelling";
  btn.textContent = { idle: t("btnRun"), busy: t("btnRunning"), cancel: t("btnCancel"), cancelling: t("btnCancelling") }[state];
}

async function cancelActiveJob() {
  const id = activeJobId;
  if (id == null) return;
  setRunButton("cancelling");
  try {
    const res = await fetch(`/api/job/${id}/cancel`, { method: "POST" });
    // 409: the job finished on its own meanwhile; the poll loop reports the outcome.
    if (!res.ok && res.status !== 409) {
      const d = await readJson(res);
      throw new Error(d.error || `Cancel failed (HTTP ${res.status})`);
    }
  } catch (err) {
    if (activeJobId === id) setRunButton("cancel");
    setAdvisory(`${tf("errOf", { what: t("lblCancel") })}: ${err.message}`, "err-text");
  }
}

function onRunButtonClick() {
  if (activeJobId != null) cancelActiveJob();
  else runStudy();
}

async function runStudy() {
  if (runInFlight) return;
  runInFlight = true;
  setRunButton("busy");
  setAdvisory(t("runningMsg"));
  try {
    if (await detectJobApi()) await runStudyJob();
    else await runStudyLegacy();
  } catch (err) {
    showRunError(err);
  } finally {
    activeJobId = null;
    runInFlight = false;
    setRunProgress(null);
    setRunButton("idle");
  }
}

function getActiveSensorObj() {
  if (!appState?.catalog || !project?.sensor) return null;
  return appState.catalog.find((c) => c.id === project.sensor.component_id) || null;
}

function getNominalBiasForSensor(sen) {
  if (!sen) return 41.0;
  if (sen.category === "pmt") {
    return strictFiniteNumber(sen.parameters?.nominal_hv_v) ?? 1000.0;
  }
  const vbr = strictFiniteNumber(sen.parameters?.breakdown_v) ?? 38.0;
  const vov = strictFiniteNumber(sen.parameters?.nominal_overvoltage_v) ?? 3.0;
  return Number((vbr + vov).toFixed(2));
}

function applyNominalSensorBias(sensorId) {
  const sen = (appState?.catalog || []).find((c) => c.id === (sensorId || project?.sensor?.component_id));
  if (!sen || !project) return null;
  const nom = getNominalBiasForSensor(sen);
  if (project.parameters?.V_bias && project.sensor.bias_v.trim() === "V_bias") {
    project.parameters.V_bias.expr = String(nom);
  } else if (project.parameters?.V_bias) {
    project.parameters.V_bias.expr = String(nom);
    project.sensor.bias_v = "V_bias";
  } else {
    project.sensor.bias_v = String(nom);
  }
  refreshSensorBiasWarnings();
  return nom;
}

function isNonFiniteNumericLiteral(raw) {
  const s = String(raw ?? "").trim();
  if (!s) return false;
  if (/^[+-]?infinity$/i.test(s) || /^nan$/i.test(s)) return true;
  if (/^[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?$/.test(s)) {
    return !Number.isFinite(Number(s));
  }
  return false;
}

// Strictly evaluates sensor.bias_v (or the parameter it references) in Volts.
// Never returns Infinity/NaN and never falls back to a fabricated default voltage.
function parseSensorBiasV(proj) {
  const expr = String(proj?.sensor?.bias_v ?? "").trim();
  if (!expr) return { kind: "unresolved", reason: "empty" };
  const params = proj?.parameters;
  const hasParam = Boolean(params && Object.prototype.hasOwnProperty.call(params, expr));
  const def = hasParam ? params[expr] : null;
  const raw = def ? String(def.expr ?? "").trim() : expr;
  if (!raw) return { kind: "unresolved", reason: "empty" };
  if (isNonFiniteNumericLiteral(raw)) return { kind: "nonfinite", raw };
  const val = strictFiniteNumber(raw);
  if (val == null) return { kind: "unresolved", reason: "expr" };
  let volts = val;
  if (hasParam) {
    const rawUnit = String(def.unit ?? "").replace(/\s+/g, "");
    const u = rawUnit.toLowerCase();
    if (rawUnit === "MV") return { kind: "unresolved", reason: "unit", unit: rawUnit };
    if (u === "" || u === "v" || u === "volt" || u === "volts" || u === "vdc") {
      volts = val;
    } else if (u === "kv" || u === "kilovolt" || u === "kilovolts") {
      volts = val * 1e3;
    } else if (u === "mv" || u === "millivolt" || u === "millivolts") {
      volts = val * 1e-3;
    } else if (u === "uv" || u === "µv" || u === "μv" || u === "microvolt" || u === "microvolts") {
      volts = val * 1e-6;
    } else {
      return { kind: "unresolved", reason: "unit", unit: rawUnit };
    }
  }
  if (!Number.isFinite(volts)) return { kind: "nonfinite", raw };
  return { kind: "ok", volts };
}

function formatBiasV(vAbs) {
  if (!Number.isFinite(vAbs)) return "—";
  if (vAbs >= 1e5 || (vAbs > 0 && vAbs < 0.05)) return vAbs.toExponential(2);
  return vAbs.toFixed(1);
}

function getSensorBiasMismatchMsg(proj = project, sen = getActiveSensorObj(), lang = currentLang) {
  if (!sen || !proj?.sensor) return null;
  const parsed = parseSensorBiasV(proj);
  const nom = getNominalBiasForSensor(sen);
  const part = escapeHtml(sen.part_number || sen.id || "");
  const cat = escapeHtml(String(sen.category || "").toUpperCase());
  if (parsed.kind === "nonfinite") {
    return lang === "tr"
      ? `⚠ Geçersiz Besleme: ${part} (${cat}) besleme gerilimi sonlu bir sayı (V) olmalıdır (nominal ${nom} V).`
      : `⚠ Invalid Bias: ${part} (${cat}) bias must be a finite voltage in V (nominal ${nom} V).`;
  }
  if (parsed.kind === "unresolved") {
    if (parsed.reason === "unit") {
      const rawU = String(parsed.unit ?? "").trim();
      const safeU = !rawU || /infinity|nan/i.test(rawU) ? "?" : escapeHtml(rawU);
      return lang === "tr"
        ? `ℹ Besleme doğrulanamadı: ${part} (${cat}) gerilim birimi ('${safeU}') tanınmadı; V, kV, mV veya µV kullanın (nominal ${nom} V).`
        : `ℹ Bias could not be verified: unrecognized voltage unit ('${safeU}') for ${part} (${cat}); use V, kV, mV, or µV (nominal ${nom} V).`;
    }
    if (parsed.reason === "empty") {
      return lang === "tr"
        ? `ℹ Besleme doğrulanamadı: ${part} (${cat}) besleme gerilimi boş (nominal ${nom} V).`
        : `ℹ Bias could not be verified: ${part} (${cat}) bias voltage is empty (nominal ${nom} V).`;
    }
    return lang === "tr"
      ? `ℹ Besleme doğrulanamadı: ${part} (${cat}) besleme ifadesi tarayıcıda çözülemedi (nominal ${nom} V).`
      : `ℹ Bias could not be verified: ${part} (${cat}) bias expression could not be resolved in the browser (nominal ${nom} V).`;
  }
  if (parsed.kind !== "ok") return null;
  const vBias = Math.abs(parsed.volts);
  const vTxt = formatBiasV(vBias);
  if (sen.category === "pmt" && vBias < 200) {
    return lang === "tr"
      ? `⚠ Fiziksel Uyumsuzluk: ${part} (PMT) şu an ${vTxt} V (SiPM aralığı) ile besleniyor! PMT için tipik HV 750–1200 V (nominal ${nom} V).`
      : `⚠ Physics Mismatch: ${part} (PMT) is biased at ${vTxt} V (SiPM range)! Typical PMT HV is 750–1200 V (nominal ${nom} V).`;
  }
  if (sen.category === "pmt" && vBias > 2500) {
    return lang === "tr"
      ? `⚠ Fiziksel Uyumsuzluk: ${part} (PMT) şu an ${vTxt} V (> 2500 V güvenli üst sınır) ile besleniyor! Nominal PMT HV ${nom} V.`
      : `⚠ Physics Mismatch: ${part} (PMT) is biased at ${vTxt} V (exceeds 2500 V safe limit)! Nominal PMT HV is ${nom} V.`;
  }
  if (sen.category === "sipm" && vBias > 120) {
    return lang === "tr"
      ? `⚠ Fiziksel Uyumsuzluk: ${part} (SiPM) şu an ${vTxt} V (PMT HV aralığı) ile besleniyor! Nominal SiPM voltajı ${nom} V.`
      : `⚠ Physics Mismatch: ${part} (SiPM) is biased at ${vTxt} V (PMT HV range)! Nominal SiPM bias is ${nom} V.`;
  }
  return null;
}

function refreshSensorBiasWarnings() {
  const msg = getSensorBiasMismatchMsg();
  const fixLbl = currentLang === "tr" ? "Nominal Voltaja Ayarla" : "Set Nominal Bias";
  for (const id of ["sensorBiasWarn", "sweepBiasWarn"]) {
    const el = $(id);
    if (!el) continue;
    if (!msg) {
      el.classList.add("hidden");
      el.innerHTML = "";
    } else {
      el.classList.remove("hidden");
      el.innerHTML = `${msg} <button type="button" class="btn small-btn" data-fixbias="1" style="margin-left:6px;">${fixLbl}</button>`;
      el.querySelector("[data-fixbias]")?.addEventListener("click", () => {
        const nom = applyNominalSensorBias();
        if ($("inpBias")) $("inpBias").value = project.sensor.bias_v;
        populateSweepParams();
        renderInspector();
        if (nom != null) setAdvisory(`✓ V_bias = ${nom} V`);
      });
    }
  }
}

function populateCoincSensors(selectedId) {
  const sel = $("selCoincSensor");
  if (!sel || !appState?.catalog) return;
  const cur = selectedId || sel.value || "hamamatsu.r9880u_110";
  const sensors = appState.catalog.filter((c) => c.category === "pmt" || c.category === "sipm");
  sel.innerHTML = sensors
    .map((c) => `<option value="${c.id}" ${c.id === cur ? "selected" : ""}>${c.vendor.split(" (")[0]} — ${c.part_number} (${c.category.toUpperCase()})</option>`)
    .join("");
}

function populateSweepParams() {
  const sel = $("selSweepParam");
  if (!sel || !project) return;
  const keys = Object.keys(project.parameters || {});
  const cur = sel.value;
  sel.innerHTML = keys
    .map((k) => `<option value="${k}" ${(cur ? k === cur : k === "R_f") ? "selected" : ""}>${k} (${project.parameters[k].unit})</option>`)
    .join("");

  const sen = getActiveSensorObj();
  const isPmt = sen?.category === "pmt";
  const opts2d = (!isPmt && keys.includes("V_bias") ? [{ k: "V_ov", u: "V" }] : []).concat(
    keys.map((k) => ({ k, u: project.parameters[k].unit }))
  );
  const defX = isPmt ? "V_bias" : "V_ov";
  const selX = $("selSweep2dX");
  const selY = $("selSweep2dY");
  if (selX) {
    const cx = selX.value;
    const useX = opts2d.some((o) => o.k === cx) ? cx : defX;
    selX.innerHTML = opts2d
      .map((o) => `<option value="${o.k}" ${o.k === useX ? "selected" : ""}>${o.k} (${o.u})</option>`)
      .join("");
    if (isPmt && $("inpSweep2dXVals")?.value.includes("1.5, 2.5")) {
      $("inpSweep2dXVals").value = "780, 840, 900, 960";
    } else if (!isPmt && useX === "V_ov" && $("inpSweep2dXVals")?.value.includes("780")) {
      $("inpSweep2dXVals").value = "1.5, 2.5, 3.5, 4.5";
    }
  }
  if (selY) {
    const cy = selY.value;
    selY.innerHTML = opts2d
      .map((o) => `<option value="${o.k}" ${(cy && opts2d.some((x) => x.k === cy) ? o.k === cy : o.k === "T_op") ? "selected" : ""}>${o.k} (${o.u})</option>`)
      .join("");
  }
  if ($("btnPresetVovTemp")) {
    $("btnPresetVovTemp").textContent = isPmt ? "HV (V_bias) × T_op" : "V_ov × T_op";
  }
  if ($("btnPresetLscintFwhm")) {
    $("btnPresetLscintFwhm").textContent = isPmt ? "L_scint × HV" : "L_scint × V_ov";
  }
  refreshSensorBiasWarnings();
}

function setSweepMode(mode) {
  const is2d = mode === "2d";
  $("btnSweepMode1d")?.classList.toggle("active", !is2d);
  $("btnSweepMode2d")?.classList.toggle("active", is2d);
  $("sweep1dPane")?.classList.toggle("hidden", is2d);
  $("sweep2dPane")?.classList.toggle("hidden", !is2d);
  setTimeout(() => { drawSweepPlot(); drawSweep2dPlots(); }, 30);
}

function viridisColor(u) {
  const t = Math.max(0, Math.min(1, u));
  const stops = [
    [68, 1, 84],
    [59, 82, 139],
    [33, 145, 140],
    [94, 201, 98],
    [253, 231, 37],
  ];
  const s = t * (stops.length - 1);
  const i = Math.min(stops.length - 2, Math.floor(s));
  const f = s - i;
  const r = Math.round(stops[i][0] + f * (stops[i + 1][0] - stops[i][0]));
  const g = Math.round(stops[i][1] + f * (stops[i + 1][1] - stops[i][1]));
  const b = Math.round(stops[i][2] + f * (stops[i + 1][2] - stops[i][2]));
  return `rgb(${r},${g},${b})`;
}

function drawSweep2dPlots() {
  if (!lastSweep2d?.cells?.length) return;
  const d = lastSweep2d;
  const metric = $("selSweep2dMetric")?.value || "resolution_pct";
  const nx = d.values_x.length;
  const ny = d.values_y.length;
  const getZ = (c) => {
    if (metric === "resolution_pct") return c.resolution_pct;
    if (metric === "photopeak_mv") return c.photopeak_mv;
    if (metric === "snr") return c.snr;
    return c.interaction_eff_pct;
  };
  const zVals = d.cells.map(getZ).filter((v) => v != null && Number.isFinite(v));
  const zMin = zVals.length ? Math.min(...zVals) : 0;
  const zMax = zVals.length ? Math.max(...zVals) : 1;
  const zSpan = Math.max(1e-9, zMax - zMin);

  const cMap = $("canvasSweepHeatmap");
  if (cMap) {
    const { ctx, w, h } = prepCanvas(cMap);
    const pad = { left: 62, right: 64, top: 22, bottom: 34 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    const cw = plotW / nx;
    const ch = plotH / ny;

    for (const cell of d.cells) {
      const z = getZ(cell);
      const u = z == null ? 0 : (z - zMin) / zSpan;
      // For FWHM (lower is better), invert colormap so bright green/yellow = better resolution
      const colorU = metric === "resolution_pct" ? 1 - u : u;
      const rx = pad.left + cell.ix * cw;
      const ry = pad.top + (ny - 1 - cell.iy) * ch;
      ctx.fillStyle = z == null ? "#1e293b" : viridisColor(colorU);
      ctx.fillRect(rx + 1, ry + 1, Math.max(2, cw - 2), Math.max(2, ch - 2));

      if (cell.is_pareto_optimal) {
        ctx.strokeStyle = "#fde047";
        ctx.lineWidth = 2.2;
        ctx.strokeRect(rx + 2, ry + 2, Math.max(2, cw - 4), Math.max(2, ch - 4));
      }
      ctx.fillStyle = colorU > 0.62 ? "#0f172a" : "#f8fafc";
      ctx.font = "bold 11px monospace";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      const lbl = z == null ? "—" : (metric === "photopeak_mv" || metric === "snr" ? z.toFixed(1) : z.toFixed(2));
      ctx.fillText(cell.is_pareto_optimal ? `★ ${lbl}` : lbl, rx + cw / 2, ry + ch / 2);
    }

    ctx.textAlign = "center";
    ctx.textBaseline = "top";
    ctx.fillStyle = "#cbd5e1";
    ctx.font = "11px monospace";
    d.values_x.forEach((vx, ix) => ctx.fillText(`${vx}`, pad.left + (ix + 0.5) * cw, pad.top + plotH + 6));
    ctx.fillStyle = "#7dd3fc";
    ctx.fillText(`${d.param_x} [${d.unit_x}]`, pad.left + plotW / 2, pad.top + plotH + 20);

    ctx.textAlign = "right";
    ctx.textBaseline = "middle";
    ctx.fillStyle = "#cbd5e1";
    d.values_y.forEach((vy, iy) => ctx.fillText(`${vy}`, pad.left - 6, pad.top + (ny - 1 - iy + 0.5) * ch));
    ctx.save();
    ctx.translate(14, pad.top + plotH / 2);
    ctx.rotate(-Math.PI / 2);
    ctx.textAlign = "center";
    ctx.fillStyle = "#fbbf24";
    ctx.fillText(`${d.param_y} [${d.unit_y}]`, 0, 0);
    ctx.restore();

    // Vertical colorbar
    const cbX = pad.left + plotW + 14;
    const cbW = 12;
    for (let k = 0; k < plotH; k++) {
      const frac = 1 - k / Math.max(1, plotH - 1);
      ctx.fillStyle = viridisColor(metric === "resolution_pct" ? 1 - frac : frac);
      ctx.fillRect(cbX, pad.top + k, cbW, 1.5);
    }
    ctx.textAlign = "left";
    ctx.textBaseline = "middle";
    ctx.fillStyle = "#cbd5e1";
    ctx.font = "10px monospace";
    ctx.fillText(zMax.toFixed(1), cbX + cbW + 4, pad.top + 4);
    ctx.fillText(zMin.toFixed(1), cbX + cbW + 4, pad.top + plotH - 4);
    drawWatermark(ctx, w, h);
  }

  const cPar = $("canvasSweepPareto");
  if (cPar) {
    const { ctx, w, h } = prepCanvas(cPar);
    const pad = { left: 58, right: 24, top: 20, bottom: 38 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    const useEff = d.pareto_x_metric === "interaction_eff_pct";
    const valid = d.cells.filter((c) => c.resolution_pct != null);
    if (!valid.length) return;
    const xs = valid.map((c) => (useEff ? c.interaction_eff_pct : c.snr));
    const ys = valid.map((c) => c.resolution_pct);
    const xSc = niceScale(Math.min(...xs) * 0.95, Math.max(...xs) * 1.05 || 1, 5);
    const ySc = niceScale(Math.min(...ys) * 0.92, Math.max(...ys) * 1.08 || 1, 5);
    const xAxisLbl = useEff ? (currentLang === "tr" ? "Verim (%) ↑" : "Efficiency (%) ↑") : "SNR ↑";
    drawNiceYAxis(ctx, pad, plotW, plotH, ySc.niceMin, ySc.niceMax, "FWHM %", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, xSc.niceMin, xSc.niceMax, xAxisLbl, 5);

    const mx = (v) => pad.left + ((v - xSc.niceMin) / Math.max(1e-9, xSc.niceMax - xSc.niceMin)) * plotW;
    const my = (v) => pad.top + plotH - ((v - ySc.niceMin) / Math.max(1e-9, ySc.niceMax - ySc.niceMin)) * plotH;

    // Dominated points
    for (const c of valid) {
      if (c.is_pareto_optimal) continue;
      const px = mx(useEff ? c.interaction_eff_pct : c.snr);
      const py = my(c.resolution_pct);
      ctx.fillStyle = "rgba(148,163,184,0.6)";
      ctx.beginPath();
      ctx.arc(px, py, 4, 0, Math.PI * 2);
      ctx.fill();
    }

    // Pareto front polyline + glowing markers + collision-free label placement
    const pCells = (d.pareto_indices || []).map((idx) => d.cells[idx]).filter((c) => c && c.resolution_pct != null);
    if (pCells.length >= 2) {
      ctx.save();
      ctx.strokeStyle = "#34d399";
      ctx.lineWidth = 2.4;
      ctx.beginPath();
      pCells.forEach((c, i) => {
        const px = mx(useEff ? c.interaction_eff_pct : c.snr);
        const py = my(c.resolution_pct);
        if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
      });
      ctx.stroke();
      ctx.restore();
    }
    ctx.font = "10px monospace";
    const pCoords = pCells.map((c) => ({ c, px: mx(useEff ? c.interaction_eff_pct : c.snr), py: my(c.resolution_pct) }));
    const placedBoxes = [];
    const candidateOffsets = [
      [8, -12], [8, 4], [-64, -12], [-64, 4], [-28, -18], [-28, 12],
    ];
    for (const { c, px, py } of pCoords) {
      ctx.fillStyle = "#fde047";
      ctx.beginPath();
      ctx.arc(px, py, 5.5, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = "#0f172a";
      ctx.lineWidth = 1.4;
      ctx.stroke();

      const lbl = `(${c.x},${c.y})`;
      const lw = ctx.measureText(lbl).width + 4;
      const lh = 12;
      let bestBox = null;
      let bestPenalty = Infinity;
      for (const [ox, oy] of candidateOffsets) {
        const bx = Math.max(pad.left + 3, Math.min(pad.left + plotW - lw - 2, px + ox));
        const by = Math.max(pad.top + 3, Math.min(pad.top + plotH - lh - 2, py + oy));
        let penalty = 0;
        for (const ob of placedBoxes) {
          const ix = Math.max(0, Math.min(bx + lw, ob.x + ob.w) - Math.max(bx, ob.x));
          const iy = Math.max(0, Math.min(by + lh, ob.y + ob.h) - Math.max(by, ob.y));
          penalty += ix * iy * 10;
        }
        for (const pt of pCoords) {
          if (pt.px >= bx - 3 && pt.px <= bx + lw + 3 && pt.py >= by - 3 && pt.py <= by + lh + 3) {
            penalty += 500;
          }
        }
        if (penalty < bestPenalty) {
          bestPenalty = penalty;
          bestBox = { x: bx, y: by, w: lw, h: lh };
          if (penalty === 0) break;
        }
      }
      if (bestBox) {
        placedBoxes.push(bestBox);
        ctx.fillStyle = "rgba(11,17,27,0.78)";
        ctx.fillRect(bestBox.x - 1, bestBox.y, bestBox.w, bestBox.h);
        ctx.fillStyle = "#e2e8f0";
        ctx.textAlign = "left";
        ctx.textBaseline = "top";
        ctx.fillText(lbl, bestBox.x + 1, bestBox.y + 1);
      }
    }
    ctx.textBaseline = "alphabetic";
    drawWatermark(ctx, w, h);
  }
}

async function verifyParetoCellInLod1(xVal, yVal) {
  if (!lastSweep2d || !project) return;
  const applyAxis = (pName, val) => {
    if (pName === "V_ov") {
      const sen = getActiveSensorObj();
      const vbr = Number(sen?.parameters?.breakdown_v || 38.0);
      if (project.parameters?.V_bias) project.parameters.V_bias.expr = String(Number((vbr + val).toFixed(3)));
    } else if (project.parameters?.[pName]) {
      project.parameters[pName].expr = String(val);
    }
  };
  applyAxis(lastSweep2d.param_x, xVal);
  applyAxis(lastSweep2d.param_y, yVal);
  renderInspector();
  $("selLod").value = "1";
  $("selSpice").value = "auto";
  setAdvisory(currentLang === "tr"
    ? `⚡ Pareto noktası (${lastSweep2d.param_x}=${xVal}, ${lastSweep2d.param_y}=${yVal}) LOD-1 / SPICE ile doğrulanıyor...`
    : `⚡ Verifying Pareto point (${lastSweep2d.param_x}=${xVal}, ${lastSweep2d.param_y}=${yVal}) in LOD-1 / SPICE...`);
  await runStudy();
  activateTab("mca");
}

// Strictly parses a comma-separated list of finite sweep values.
// Never silently drops invalid, blank, or non-finite entries (e.g. "1.5, 1e400, 2.5"):
// throws an error naming the field (`values`, `values_x`, `values_y`) and item index
// without leaking raw "Infinity" or "NaN" strings into the UI.
function parseSweepValueList(raw, fieldName, minCount = 1, lang = currentLang) {
  const s = String(raw ?? "").trim();
  const field = String(fieldName || "values");
  const isTr = lang === "tr";
  if (!s) {
    throw new Error(
      isTr
        ? `${field}: en az ${minCount} sonlu sayısal değer girin.`
        : `${field}: enter at least ${minCount} finite numeric value${minCount === 1 ? "" : "s"}.`
    );
  }
  const parts = s.split(",");
  const values = [];
  for (let i = 0; i < parts.length; i++) {
    const tok = parts[i].trim();
    const num = strictFiniteNumber(tok);
    if (num == null) {
      const itemRef = `${field}[${i}]`;
      const safeTok = !tok
        ? (isTr ? "(boş)" : "(empty)")
        : (/infinity|nan/i.test(tok) ? (isTr ? "(sonlu olmayan değer)" : "(non-finite literal)") : `'${tok}'`);
      throw new Error(
        isTr
          ? `${itemRef}: geçersiz veya sonlu olmayan sayı ${safeTok}.`
          : `${itemRef}: invalid or non-finite number ${safeTok}.`
      );
    }
    values.push(num);
  }
  if (values.length < minCount) {
    throw new Error(
      isTr
        ? `${field}: en az ${minCount} sonlu sayısal değer girin.`
        : `${field}: enter at least ${minCount} finite numeric value${minCount === 1 ? "" : "s"}.`
    );
  }
  return values;
}

async function runSweep2dStudy() {
  const btn = $("btnRunSweep2d");
  if (!btn) return;
  refreshSensorBiasWarnings();
  btn.disabled = true;
  const orig = btn.textContent;
  btn.textContent = "⏳ 2B...";
  try {
    const param_x = $("selSweep2dX").value;
    const param_y = $("selSweep2dY").value;
    const values_x = parseSweepValueList($("inpSweep2dXVals").value, "values_x", 2);
    const values_y = parseSweepValueList($("inpSweep2dYVals").value, "values_y", 2);
    const fastLod0 = $("chkSweep2dFast")?.checked ?? true;
    const res = await fetch("/api/sweep-2d", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        project,
        param_x,
        values_x,
        param_y,
        values_y,
        lod: fastLod0 ? "0" : $("selLod").value,
        spice: fastLod0 ? "behavioral" : $("selSpice").value,
      }),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || "2D sweep failed");
    lastSweep2d = data;
    const pCount = data.pareto_indices?.length || 0;
    const bestFwhm = data.cells.filter((c) => c.resolution_pct != null).sort((a, b) => a.resolution_pct - b.resolution_pct)[0];
    const totalHits = data.cells.reduce((s, c) => s + c.cache_hits, 0);
    const totalStages = data.cells.reduce((s, c) => s + c.total_stages, 0);
    $("sweepMeta").textContent = `${data.param_x} × ${data.param_y} (${values_x.length}×${values_y.length}) · ${data.electronics_backend} · ${pCount} Pareto · ${data.total_elapsed_ms.toFixed(0)} ms`;
    if ($("sweep2dMetrics")) {
      $("sweep2dMetrics").innerHTML = `
        <div class="metric-card"><span>${currentLang === "tr" ? "2B Izgara" : "2D Grid"}</span><strong>${values_x.length} × ${values_y.length} = ${data.cells.length}</strong><small>${data.param_x} × ${data.param_y}</small></div>
        <div class="metric-card"><span>Pareto Optimum</span><strong>${pCount}</strong><small>FWHM ↓ vs ${data.pareto_x_metric === "interaction_eff_pct" ? (currentLang === "tr" ? "Verim ↑" : "Eff ↑") : "SNR ↑"}</small></div>
        <div class="metric-card"><span>${currentLang === "tr" ? "En İyi FWHM" : "Best FWHM"}</span><strong>${bestFwhm ? bestFwhm.resolution_pct.toFixed(2) + "%" : "—"}</strong><small>${bestFwhm ? `${data.param_x}=${bestFwhm.x}, ${data.param_y}=${bestFwhm.y}` : ""}</small></div>
        <div class="metric-card"><span>DAG Cache</span><strong>${totalHits}/${totalStages}</strong><small>${data.total_elapsed_ms.toFixed(0)} ms (${fastLod0 ? "Fast LOD-0" : data.electronics_backend})</small></div>
      `;
    }
    const tb = $("sweep2dTable")?.querySelector("tbody");
    if (tb) {
      tb.innerHTML = data.cells
        .map((c, idx) => `<tr style="text-align:right; border-bottom:1px solid var(--border-soft); ${c.is_pareto_optimal ? "background:rgba(52,211,153,0.10);" : ""}">
          <td style="padding:3px 6px; color:var(--info-link);">${c.x}</td>
          <td style="padding:3px 6px; color:var(--warn-accent);">${c.y}</td>
          <td style="padding:3px 6px;">${c.interaction_eff_pct.toFixed(1)}</td>
          <td style="padding:3px 6px;">${c.photopeak_mv != null ? c.photopeak_mv.toFixed(1) : "—"}</td>
          <td style="padding:3px 6px; font-weight:${c.is_pareto_optimal ? "700" : "400"};">${c.resolution_pct != null ? c.resolution_pct.toFixed(2) : "—"}</td>
          <td style="padding:3px 6px;">${c.snr.toFixed(1)}</td>
          <td style="padding:3px 6px; color:${c.is_pareto_optimal ? "var(--warn-fg)" : "var(--muted)"};">${c.is_pareto_optimal ? "★ Pareto" : "—"}</td>
          <td style="padding:3px 6px; color:var(--ok-accent);">${c.cache_hits}/${c.total_stages}</td>
          <td style="padding:3px 6px;"><button type="button" class="btn small-btn" data-verpareto="${idx}" style="padding:1px 6px; font-size:10px;">⚡ LOD-1</button></td>
        </tr>`).join("");
      tb.querySelectorAll("[data-verpareto]").forEach((b) => {
        b.addEventListener("click", () => {
          const cell = data.cells[Number(b.dataset.verpareto)];
          if (cell) verifyParetoCellInLod1(cell.x, cell.y);
        });
      });
    }
    drawSweep2dPlots();
    setAdvisory(`✓ ${tf("msgSweep2dDone", { x: data.param_x, y: data.param_y, n: pCount, ms: data.total_elapsed_ms.toFixed(0) })}`);
  } catch (err) {
    setAdvisory(`${tf("errOf", { what: t("lbl2DSweep") })}: ${escapeHtml(err.message)}`, "err-text");
  } finally {
    btn.disabled = false;
    btn.textContent = orig;
  }
}

function drawSweepPlot() {
  const canvas = $("canvasSweep");
  if (!canvas || !lastSweep?.points?.length) return;
  const pts = lastSweep.points;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 58, right: 54, top: 20, bottom: 28 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  drawGrid(ctx, pad, plotW, plotH);

  const xs = pts.map((p) => p.value);
  const xMin = Math.min(...xs), xMax = Math.max(...xs);
  const xSpan = Math.max(1e-9, xMax - xMin);
  const pks = pts.map((p) => p.photopeak_mv || 0);
  const res = pts.map((p) => p.resolution_pct || 0);
  const pkMax = Math.max(10, ...pks) * 1.15;
  const rMax = Math.max(5, ...res) * 1.25;

  const drawSeries = (ys, yMax, col) => {
    ctx.strokeStyle = col; ctx.fillStyle = col; ctx.lineWidth = 2.1; ctx.beginPath();
    pts.forEach((p, idx) => { const x = pad.left + ((p.value - xMin) / xSpan) * plotW, y = pad.top + plotH - (ys[idx] / yMax) * plotH; if (idx === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y); });
    ctx.stroke();
    pts.forEach((p, idx) => { const x = pad.left + ((p.value - xMin) / xSpan) * plotW, y = pad.top + plotH - (ys[idx] / yMax) * plotH; ctx.beginPath(); ctx.arc(x, y, 4, 0, Math.PI * 2); ctx.fill(); });
  };
  drawSeries(pks, pkMax, "#38bdf8");
  drawSeries(res, rMax, "#f59e0b");

  ctx.font = "11px monospace";
  for (let i = 0; i <= 4; i++) {
    const y = pad.top + (plotH * i) / 4 + 4;
    ctx.fillStyle = "#7dd3fc"; ctx.fillText(`${((pkMax * (4 - i)) / 4).toFixed(0)} mV`, 4, y);
    ctx.fillStyle = "#fbbf24"; ctx.fillText(`${((rMax * (4 - i)) / 4).toFixed(1)}%`, w - 48, y);
  }
  ctx.fillStyle = "#94a3b8";
  pts.forEach((p) => ctx.fillText(`${p.value}`, pad.left + ((p.value - xMin) / xSpan) * plotW - 10, h - 8));
  drawWatermark(ctx, w, h);
}

let activeSweepJobId = null;

// 8787 queues the sweep (202 + job_id); the legacy server answers synchronously with the report.
// Returns the report, or null when the job was cancelled.
async function pollSweepJob(btn, jobId) {
  activeSweepJobId = jobId;
  btn.disabled = false;
  btn.textContent = t("btnCancel");
  setRunProgress(0);
  try {
    for (;;) {
      const r = await fetch(`/api/job/${jobId}`);
      const job = await readJson(r);
      if (!r.ok) throw new Error(job.error || `Job poll failed (HTTP ${r.status})`);
      if (job.status === "done") return job.result;
      if (job.status === "error") throw apiError({ error: job.error || "Sweep failed", kind: job.error_kind }, "Sweep failed");
      if (job.status === "cancelled") {
        setAdvisory(`${t("jobCancelled")} (job ${job.job_id}).`, "warn-text");
        return null;
      }
      const p = job.progress;
      setRunProgress(p && p.total > 0 ? p.fraction : 0);
      setAdvisory(job.status === "queued" ? describeJob(job) : `${t("btnSweeping")} ${p ? `${p.done}/${p.total}` : ""}${job.cancel_requested ? " · cancelling" : ""}`);
      await sleep(JOB_POLL_MS);
    }
  } finally {
    activeSweepJobId = null;
    setRunProgress(null);
  }
}

async function cancelSweepJob(btn) {
  btn.disabled = true;
  try {
    await fetch(`/api/job/${activeSweepJobId}/cancel`, { method: "POST" });
  } finally {
    btn.disabled = false;
  }
}

async function runSweepStudy() {
  const btn = $("btnRunSweep");
  if (activeSweepJobId != null) return cancelSweepJob(btn);
  btn.disabled = true;
  btn.textContent = t("btnSweeping");
  try {
    const parameter = $("selSweepParam").value;
    const values = parseSweepValueList($("inpSweepVals").value, "values", 1);
    const res = await fetch("/api/sweep", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ project, parameter, values, lod: $("selLod").value, spice: $("selSpice").value }),
    });
    let data = await res.json();
    if (!res.ok) throw new Error(data.error || "Sweep failed");
    if (res.status === 202 && data.job_id != null) data = await pollSweepJob(btn, data.job_id);
    if (!data) return;
    lastSweep = data;
    announceArchive(data.run_id);
    $("sweepMeta").textContent = `${data.parameter} [${data.unit}] · ${data.transport_backend} → ${data.electronics_backend} · ${data.total_elapsed_ms.toFixed(0)} ms`;
    const tbody = $("sweepTable").querySelector("tbody");
    tbody.innerHTML = data.points
      .map((pt) => `<tr style="text-align:right; border-bottom:1px solid var(--border-soft);">
        <td style="padding:4px 8px; color:var(--info-link);">${pt.value}</td>
        <td style="padding:4px 8px;">${pt.interaction_eff_pct.toFixed(1)}</td>
        <td style="padding:4px 8px;">${pt.photopeak_mv != null ? pt.photopeak_mv.toFixed(1) : "—"}</td>
        <td style="padding:4px 8px;">${pt.resolution_pct != null ? pt.resolution_pct.toFixed(2) : "—"}</td>
        <td style="padding:4px 8px; color:${pt.clipped_events > 0 || pt.clipped_fraction_pct > 1 ? "var(--warn-accent)" : "var(--muted)"};" title="near-rail peaks: ${(pt.clipped_fraction_pct ?? 0).toFixed(1)} %">${pt.clipped_events}${pt.clipped_fraction_pct > 1 ? ` (${pt.clipped_fraction_pct.toFixed(0)}%)` : ""}</td>
        <td style="padding:4px 8px; color:var(--ok-accent);">${pt.cache_hits}/${pt.total_stages}</td>
        <td style="padding:4px 8px;">${pt.elapsed_ms.toFixed(1)}</td>
      </tr>`).join("");
    drawSweepPlot();
  drawSweep2dPlots();
    setAdvisory(`✓ ${tf("msgSweepDone", { p: data.parameter, n: data.points.length, ms: data.total_elapsed_ms.toFixed(0) })}`);
  } catch (err) {
    setAdvisory(`${tf("errOf", { what: t("lblSweep") })}: ${escapeHtml(err.message)}`, "err-text");
  } finally {
    btn.disabled = false;
    btn.textContent = t("btnRunSweep");
  }
}

// === Optics (LOD-1.5): POST /api/optics + /api/optics/compare (df-optics engine) ===
function opticsRequestFromUi() {
  const photons = Math.round(Number($("numOpticsPhotons").value));
  const pde = Number($("numOpticsPde").value);
  const arrN = Math.round(Number($("selOpticsArray")?.value || 1));
  const req = {
    crystal: $("selOpticsCrystal").value,
    finish: $("selOpticsFinish").value,
    lut_profile: $("selOpticsLut")?.value || "analytic_polished_esr",
    grease: $("chkOpticsGrease").checked,
    detector: $("chkOpticsDetector").checked,
    pde: Number.isFinite(pde) ? pde : 0.3,
    photons: Number.isFinite(photons) && photons > 0 ? photons : 2000,
  };
  if (arrN > 1) {
    // Monolithic 12 x 12 x 10 mm block with off-center gamma deposit to show Anger positioning & DOI spread
    req.half_sizes = [6.0, 6.0, 5.0];
    req.sipm_array = [arrN, arrN];
    req.sipm_dead_gap_mm = 0.2;
    req.emission_pos_mm = [2.2, -1.6, 2.5];
  }
  return req;
}

async function postOptics(path, req) {
  const res = await fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(req),
  });
  const data = await readJson(res);
  if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
  return data;
}

function renderOpticsSummary() {
  const box = $("opticsMetrics");
  if (!box) return;
  if (!lastOptics) {
    box.innerHTML = `<div class="metric-card"><span>${escapeHtml(t("opticsEmpty"))}</span></div>`;
    return;
  }
  const r = lastOptics;
  const mean = r.mean_arrival_ns != null ? `${Number(r.mean_arrival_ns).toFixed(2)} ns` : "—";
  const arr = r.array_readout;
  const angerCard = arr
    ? `<div class="metric-card"><span>${escapeHtml(t("opticsKpiAnger"))}</span><strong>${arr.x_anger_mm != null ? `${Number(arr.x_anger_mm).toFixed(2)}, ${Number(arr.y_anger_mm).toFixed(2)} mm` : "—"}</strong><small>σ_xy ${arr.sigma_xy_mm != null ? Number(arr.sigma_xy_mm).toFixed(2) : "—"} mm · err ${arr.position_error_mm != null ? Number(arr.position_error_mm).toFixed(2) : "—"} mm · gap ${arr.dead_gap_hits ?? 0}</small></div>`
    : "";
  box.innerHTML = `
    <div class="metric-card"><span>${escapeHtml(t("opticsKpiEmitted"))}</span><strong>${r.emitted.toLocaleString()}</strong></div>
    <div class="metric-card"><span>${escapeHtml(t("opticsKpiDetected"))}</span><strong>${r.detected.toLocaleString()}</strong><small>${escapeHtml(t("opticsThAbsorbed"))}: ${r.absorbed.toLocaleString()} · ${escapeHtml(t("opticsThEscaped"))}: ${r.escaped.toLocaleString()} · ${escapeHtml(t("opticsThLost"))}: ${r.lost.toLocaleString()}</small></div>
    <div class="metric-card"><span>${escapeHtml(t("opticsKpiLce"))}</span><strong>${(r.lce * 100).toFixed(2)}%</strong></div>
    <div class="metric-card"><span>${escapeHtml(t("opticsKpiMeanArrival"))}</span><strong>${mean}</strong></div>${angerCard}`;
}

function renderOpticsCompare() {
  const box = $("opticsCompareTable");
  if (!box) return;
  const rows = lastOpticsCompare?.rows || [];
  if (!rows.length) {
    box.innerHTML = `<p class="small muted">${escapeHtml(t("opticsEmpty"))}</p>`;
    return;
  }
  const cols = [
    [t("opticsThFinish"), (row) => `<code>${escapeHtml(row.finish)}</code>`],
    [t("opticsThLce"), (row) => `<strong>${(row.lce * 100).toFixed(2)}%</strong>`],
    [t("opticsThDetected"), (row) => row.detected.toLocaleString()],
    [t("opticsThAbsorbed"), (row) => row.absorbed.toLocaleString()],
    [t("opticsThEscaped"), (row) => row.escaped.toLocaleString()],
    [t("opticsThLost"), (row) => row.lost.toLocaleString()],
    [t("opticsThMeanNs"), (row) => (row.mean_arrival_ns != null ? Number(row.mean_arrival_ns).toFixed(2) : "—")],
  ];
  box.innerHTML = `<table class="hist-table"><thead><tr>${cols.map(([h]) => `<th>${escapeHtml(h)}</th>`).join("")}</tr></thead><tbody>${rows
    .map((row) => `<tr>${cols.map(([, cell]) => `<td>${cell(row)}</td>`).join("")}</tr>`)
    .join("")}</tbody></table><div class="small muted" style="margin-top:4px;">${escapeHtml(tf("opticsCompareNote", { n: (rows[0]?.emitted ?? 0).toLocaleString() }))}</div>`;
}

function opticsHistBinGeometry(pts) {
  if (!Array.isArray(pts) || !pts.length) return null;
  const n = pts.length;
  const centers = pts.map((p) => Number(p[0]));
  if (centers.some((c) => !Number.isFinite(c))) return null;
  const edges = new Array(n + 1);
  if (n === 1) {
    const c0 = centers[0];
    const half = c0 > 0 ? c0 : 0.5;
    edges[0] = c0 > 0 ? 0 : c0 - half;
    edges[1] = c0 + half;
  } else {
    for (let i = 1; i < n; i++) {
      edges[i] = 0.5 * (centers[i - 1] + centers[i]);
    }
    const leftEdge = centers[0] - 0.5 * (centers[1] - centers[0]);
    const rightEdge = centers[n - 1] + 0.5 * (centers[n - 1] - centers[n - 2]);
    edges[0] = Math.abs(leftEdge) < 1e-12 ? 0 : leftEdge;
    edges[n] = rightEdge;
  }
  const xMin = edges[0];
  const xMax = Math.max(xMin + 1e-6, edges[n]);
  return { xMin, xMax, edges };
}

function drawOpticsPlots() {
  const canvas = $("canvasOpticsHist");
  if (!canvas || !lastOptics?.arrival_hist?.length) return;
  const pts = lastOptics.arrival_hist; // [[center ns, count], ...]
  const geom = opticsHistBinGeometry(pts);
  if (!geom) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 56, right: 20, top: 22, bottom: 32 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  const { xMin, xMax, edges } = geom;
  const xSpan = Math.max(1e-6, xMax - xMin);
  const cMax = Math.max(1, ...pts.map((p) => Number(p[1]) || 0)) * 1.12;
  drawNiceYAxis(ctx, pad, plotW, plotH, 0, cMax, t("opticsAxisCounts"), 4);
  drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, "ns", 5);
  ctx.fillStyle = "#38bdf8";
  pts.forEach((p, i) => {
    const count = Math.max(0, Number(p[1]) || 0);
    const bh = (count / cMax) * plotH;
    const px0 = pad.left + ((edges[i] - xMin) / xSpan) * plotW;
    const px1 = pad.left + ((edges[i + 1] - xMin) / xSpan) * plotW;
    const leftPx = Math.min(px0, px1);
    const spanPx = Math.abs(px1 - px0);
    const gap = spanPx >= 3 ? 1 : 0;
    const barW = Math.max(1, spanPx - gap);
    ctx.fillRect(leftPx + gap * 0.5, pad.top + plotH - bh, barW, bh);
  });
  drawWatermark(ctx, w, h);
  drawOpticsArrayMap();
}

function drawOpticsArrayMap() {
  const canvas = $("canvasOpticsArray");
  const badge = $("opticsAngerBadge");
  if (!canvas) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  const arr = lastOptics?.array_readout;
  if (!arr || !arr.nx || !arr.ny) {
    if (badge) badge.textContent = "1×1";
    ctx.font = "12px system-ui, sans-serif";
    ctx.fillStyle = "#94a3b8";
    ctx.fillText(t("opticsArrayHint"), 18, h / 2);
    return;
  }
  const { nx, ny, counts } = arr;
  const maxC = Math.max(1, ...counts);
  const pad = 28;
  const side = Math.max(60, Math.min(w - 2 * pad, h - 2 * pad));
  const ox = (w - side) / 2;
  const oy = (h - side) / 2;
  const cw = side / nx;
  const ch = side / ny;
  for (let iy = 0; iy < ny; iy++) {
    for (let ix = 0; ix < nx; ix++) {
      const c = counts[iy * nx + ix] || 0;
      const frac = Math.sqrt(c / maxC);
      const r = Math.round(15 + 240 * Math.pow(frac, 1.3));
      const g = Math.round(25 + 195 * Math.sin(frac * Math.PI * 0.85));
      const b = Math.round(60 + 185 * (1 - frac * 0.65));
      const x = ox + ix * cw;
      const y = oy + (ny - 1 - iy) * ch;
      ctx.fillStyle = `rgb(${r},${g},${b})`;
      ctx.fillRect(x + 1, y + 1, Math.max(2, cw - 2), Math.max(2, ch - 2));
      if (nx <= 4) {
        ctx.fillStyle = frac > 0.55 ? "#0b1220" : "#e2e8f0";
        ctx.font = "10px monospace";
        ctx.fillText(String(c), x + 4, y + ch / 2 + 3);
      }
    }
  }
  ctx.strokeStyle = "#475569";
  ctx.strokeRect(ox, oy, side, side);
  const hs = opticsHalfSizes();
  const mapX = (xm) => ox + ((xm + hs[0]) / (2 * hs[0])) * side;
  const mapY = (ym) => oy + side - ((ym + hs[1]) / (2 * hs[1])) * side;
  if (Array.isArray(arr.true_xy_mm)) {
    const tx = mapX(arr.true_xy_mm[0]);
    const ty = mapY(arr.true_xy_mm[1]);
    ctx.strokeStyle = "#22d3ee";
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.arc(tx, ty, 6, 0, Math.PI * 2);
    ctx.stroke();
  }
  if (arr.x_anger_mm != null && arr.y_anger_mm != null) {
    const ax = mapX(arr.x_anger_mm);
    const ay = mapY(arr.y_anger_mm);
    ctx.strokeStyle = "#facc15";
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(ax - 7, ay);
    ctx.lineTo(ax + 7, ay);
    ctx.moveTo(ax, ay - 7);
    ctx.lineTo(ax, ay + 7);
    ctx.stroke();
  }
  if (badge) {
    badge.textContent = `${nx}×${ny} · Anger (${arr.x_anger_mm != null ? Number(arr.x_anger_mm).toFixed(2) : "—"}, ${arr.y_anger_mm != null ? Number(arr.y_anger_mm).toFixed(2) : "—"}) mm · σ_xy ${arr.sigma_xy_mm != null ? Number(arr.sigma_xy_mm).toFixed(2) : "—"} mm`;
  }
}

// Ray-trace preview: the engine returns the first 200 photon paths (polyline vertices in mm,
// birth point first) with their outcome; draw them inside the crystal box, rotatable.
const OPTICS_TRACK_COLORS = { detected: "#38bdf8", absorbed: "#f59e0b", escaped: "#f472b6", lost: "#64748b" };
const opticsView = { yaw: 0.3, yaw0: 0.3, phase: 0, pitch: 0.38, reveal: 1, revealStart: 0, dragging: null, raf: 0 };

function opticsHalfSizes() {
  const hs = lastOptics?.half_sizes;
  return Array.isArray(hs) && hs.length === 3 ? hs : [3, 3, 20];
}

function drawOpticsTracks() {
  const canvas = $("canvasOpticsTracks");
  if (!canvas) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#070d1a";
  ctx.fillRect(0, 0, w, h);
  const tracks = lastOptics?.tracks || [];
  if (!tracks.length) {
    ctx.fillStyle = "#94a3b8";
    ctx.font = "13px sans-serif";
    ctx.fillText(t("opticsEmpty"), 16, 28);
    return;
  }
  const [hx, hy, hz] = opticsHalfSizes();
  const cy = Math.cos(opticsView.yaw), sy = Math.sin(opticsView.yaw);
  const cp = Math.cos(opticsView.pitch), sp = Math.sin(opticsView.pitch);
  // the long crystal axis (z) runs across the screen; yaw turns it, pitch tilts the view
  const view = (p) => {
    const u = p[2] * cy + p[0] * sy;
    const d = -p[2] * sy + p[0] * cy;
    const v = p[1] * cp - d * sp;
    const depth = p[1] * sp + d * cp;
    return [u, v, depth];
  };
  const corners = [];
  for (const x of [-hx, hx]) for (const y of [-hy, hy]) for (const z of [-hz, hz]) corners.push([x, y, z]);
  const vc = corners.map(view);
  const ext = Math.max(...vc.map((c) => Math.abs(c[0]))) * 1.08;
  const exv = Math.max(...vc.map((c) => Math.abs(c[1]))) * 1.25;
  const scale = Math.min((w - 40) / (2 * ext), (h - 60) / (2 * exv));
  const ox = w / 2, oy = h / 2 + 8;
  const P = (p) => {
    const q = view(p);
    return [ox + q[0] * scale, oy - q[1] * scale, q[2]];
  };
  // detector face (+Z)
  const det = [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]].map(P);
  ctx.beginPath();
  det.forEach((q, i) => (i ? ctx.lineTo(q[0], q[1]) : ctx.moveTo(q[0], q[1])));
  ctx.closePath();
  ctx.fillStyle = lastOptics?.detected != null && $("chkOpticsDetector")?.checked !== false ? "rgba(52,211,153,0.22)" : "rgba(148,163,184,0.10)";
  ctx.fill();
  ctx.strokeStyle = "rgba(52,211,153,0.9)";
  ctx.lineWidth = 1.5;
  ctx.stroke();
  // tracks, revealed progressively after a new run
  const nShow = Math.max(1, Math.round(tracks.length * opticsView.reveal));
  // other outcomes faint underneath, detected paths bright on top
  for (const pass of [0, 1]) {
    ctx.lineWidth = pass ? 1.1 : 0.8;
    for (let k = 0; k < nShow; k++) {
      const tr = tracks[k];
      const det = tr.status === "detected";
      if (det !== (pass === 1)) continue;
      const pts = tr.points || [];
      if (pts.length < 2) continue;
      ctx.strokeStyle = OPTICS_TRACK_COLORS[tr.status] || "#94a3b8";
      ctx.globalAlpha = det ? 0.8 : 0.2;
      ctx.beginPath();
      pts.forEach((p, i) => {
        const q = P(p);
        i ? ctx.lineTo(q[0], q[1]) : ctx.moveTo(q[0], q[1]);
      });
      ctx.stroke();
    }
  }
  // birth points and detector hits
  ctx.globalAlpha = 1;
  for (let k = 0; k < nShow; k++) {
    const tr = tracks[k];
    const pts = tr.points || [];
    if (!pts.length) continue;
    const b = P(pts[0]);
    ctx.fillStyle = "rgba(226,232,240,0.55)";
    ctx.fillRect(b[0] - 1, b[1] - 1, 2, 2);
    if (tr.status === "detected") {
      const e = P(pts[pts.length - 1]);
      ctx.fillStyle = "#e0f2fe";
      ctx.beginPath();
      ctx.arc(e[0], e[1], 2.2, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  // crystal edges
  const edges = [[0, 1], [2, 3], [4, 5], [6, 7], [0, 2], [1, 3], [4, 6], [5, 7], [0, 4], [1, 5], [2, 6], [3, 7]];
  const pc = corners.map(P);
  ctx.strokeStyle = "rgba(203,213,225,0.75)";
  ctx.lineWidth = 1.1;
  edges.forEach(([a, b]) => {
    ctx.beginPath();
    ctx.moveTo(pc[a][0], pc[a][1]);
    ctx.lineTo(pc[b][0], pc[b][1]);
    ctx.stroke();
  });
  // labels and legend
  const dc = det.reduce((a, q) => [a[0] + q[0] / 4, a[1] + q[1] / 4], [0, 0]);
  ctx.font = "12px sans-serif";
  ctx.fillStyle = "#6ee7b7";
  ctx.fillText(t("opticsDetFace"), Math.min(w - 150, dc[0] + 10), Math.max(16, dc[1] - 70));
  const counts = {};
  tracks.slice(0, nShow).forEach((tr) => (counts[tr.status] = (counts[tr.status] || 0) + 1));
  let lx = 12;
  ctx.font = "12px monospace";
  const names = { detected: t("opticsTrkDetected"), absorbed: t("opticsTrkAbsorbed"), escaped: t("opticsTrkEscaped"), lost: t("opticsTrkLost") };
  for (const key of ["detected", "absorbed", "escaped", "lost"]) {
    const label = `${names[key]} ${counts[key] || 0}`;
    ctx.fillStyle = OPTICS_TRACK_COLORS[key];
    ctx.fillRect(lx, h - 22, 10, 10);
    ctx.fillStyle = "#cbd5e1";
    ctx.fillText(label, lx + 14, h - 13);
    lx += ctx.measureText(label).width + 30;
  }
  ctx.fillStyle = "#94a3b8";
  const dims = `${(2 * hx).toFixed(0)} × ${(2 * hy).toFixed(0)} × ${(2 * hz).toFixed(0)} mm · ${nShow}/${tracks.length} ${t("opticsPaths")}`;
  ctx.fillText(dims, w - ctx.measureText(dims).width - 12, h - 13);
  drawWatermark(ctx, w, h);
}

function opticsTracksLoop(ts) {
  opticsView.raf = 0;
  const canvas = $("canvasOpticsTracks");
  if (!canvas || !lastOptics?.tracks?.length || canvas.offsetParent === null) return;
  if (opticsView.reveal < 1) {
    if (!opticsView.revealStart) opticsView.revealStart = ts;
    opticsView.reveal = Math.min(1, (ts - opticsView.revealStart) / 1800);
  }
  if ($("chkOpticsSpin")?.checked && !opticsView.dragging) {
    // gentle swing around the long axis so the crystal stays readable
    opticsView.phase += 0.012;
    opticsView.yaw = opticsView.yaw0 + 0.55 * Math.sin(opticsView.phase);
  }
  drawOpticsTracks();
  if (opticsView.reveal < 1 || $("chkOpticsSpin")?.checked) opticsView.raf = requestAnimationFrame(opticsTracksLoop);
}

function kickOpticsTracks(reveal) {
  if (reveal) {
    opticsView.reveal = 0;
    opticsView.revealStart = 0;
  }
  if (!opticsView.raf) opticsView.raf = requestAnimationFrame(opticsTracksLoop);
}

function initOpticsTracksView() {
  const canvas = $("canvasOpticsTracks");
  if (!canvas) return;
  canvas.addEventListener("pointerdown", (e) => {
    opticsView.dragging = { x: e.clientX, y: e.clientY, yaw: opticsView.yaw, pitch: opticsView.pitch };
    canvas.setPointerCapture?.(e.pointerId);
  });
  canvas.addEventListener("pointermove", (e) => {
    const d = opticsView.dragging;
    if (!d) return;
    opticsView.yaw = d.yaw + (e.clientX - d.x) * 0.01;
    opticsView.pitch = Math.max(-1.3, Math.min(1.3, d.pitch + (e.clientY - d.y) * 0.01));
    drawOpticsTracks();
  });
  const end = () => {
    opticsView.dragging = null;
    opticsView.yaw0 = opticsView.yaw - 0.55 * Math.sin(opticsView.phase);
    kickOpticsTracks(false);
  };
  canvas.addEventListener("pointerup", end);
  canvas.addEventListener("pointercancel", end);
  $("chkOpticsSpin")?.addEventListener("change", () => kickOpticsTracks(false));
}

async function runOpticsStudy() {
  const req = opticsRequestFromUi();
  $("opticsStatus").textContent = t("opticsMsgRunning");
  const isLatest = claimRun("optics");
  try {
    const [single, compare] = await Promise.all([
      postOptics("/api/optics", req),
      postOptics("/api/optics/compare", req),
    ]);
    if (!isLatest()) return;
    lastOptics = single;
    lastOpticsCompare = compare;
    renderOpticsSummary();
    renderOpticsCompare();
    drawOpticsPlots();
    kickOpticsTracks(true);
    const warnStr = Array.isArray(single.warnings) && single.warnings.length ? ` · ⚠ ${single.warnings[0]}` : "";
    $("opticsStatus").textContent = `${t("opticsMsgDone")} · LCE ${(single.lce * 100).toFixed(2)}%${warnStr}`;
  } catch (err) {
    if (!isLatest()) return;
    $("opticsStatus").textContent = `${tf("errOf", { what: t("lblOptics") })}: ${err.message}`;
  }
}

// === Imaging: POST /api/imaging (df-imaging engines: FBP / OSEM / muon tomography) ===
let lastImaging = null;

function imagingRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  return {
    mode: $("selImgMode").value,
    n: Math.round(num("numImgN", 64)),
    n_angles: Math.round(num("numImgAngles", 90)),
    filter: $("selImgFilter").value,
    method: $("selImgMethod").value,
    iterations: Math.round(num("numImgIter", 20)),
    n_subsets: Math.round(num("numImgSubsets", 8)),
    voxel_mm: num("numImgVoxel", 5),
    muon_momentum_mev_c: num("numImgMomentum", 3000),
    tracks: Math.round(num("numImgTracks", 2000)),
    events: Math.round(num("numImgEvents", 800)),
    energy_res_pct: num("numImgEres", 2),
    seed: Math.round(num("numImgSeed", 42)),
  };
}

/** colormap name -> v in [0,1] -> [r,g,b] (0..255) */
function imagingColor(name, v) {
  const x = Math.min(1, Math.max(0, v));
  if (name === "gray") return [x * 255, x * 255, x * 255];
  if (name === "jet") {
    const c = (lo, hi) => Math.min(1, Math.max(0, (x - lo) / (hi - lo)));
    return [c(0.125, 0.625) * 255, Math.min(1, Math.min(x / 0.5, (1 - x) / 0.5)) * 255, c(0.375, 0.875) * 255];
  }
  // viridis: piecewise-linear through anchor stops
  const stops = [
    [0.27, 0.0, 0.33], [0.23, 0.32, 0.55], [0.13, 0.57, 0.55],
    [0.35, 0.78, 0.37], [0.99, 0.9, 0.15],
  ];
  const f = x * (stops.length - 1);
  const i = Math.min(stops.length - 2, Math.floor(f));
  const u = f - i;
  return stops[i].map((s, k) => (s + (stops[i + 1][k] - s) * u) * 255);
}

/** Current slice of the last imaging response as a 2-D matrix (row-major). */
function imagingSliceMatrix() {
  if (!lastImaging) return null;
  const dims = lastImaging.dims;
  const field = lastImaging.mode === "muon3d" ? lastImaging.density : lastImaging.image;
  if (!field || !dims) return null;
  const slice = Number($("rngImgSlice")?.value || 0);
  if (dims.length === 2) {
    const n = dims[0];
    const out = [];
    for (let j = 0; j < n; j++) out.push(field.slice(j * n, (j + 1) * n));
    return out;
  }
  const n = dims[0];
  const s = Math.max(0, Math.min(n - 1, Math.round(slice)));
  const axis = $("selImgAxis")?.value || "xy";
  const out = [];
  if (axis === "xy") {
    for (let j = 0; j < n; j++) out.push(field.slice((s * n + j) * n, (s * n + j + 1) * n));
  } else if (axis === "xz") {
    for (let k = 0; k < n; k++) {
      const row = [];
      for (let i = 0; i < n; i++) row.push(field[(k * n + s) * n + i]);
      out.push(row);
    }
  } else {
    for (let k = 0; k < n; k++) {
      const row = [];
      for (let j = 0; j < n; j++) row.push(field[(k * n + j) * n + s]);
      out.push(row);
    }
  }
  return out;
}

function drawImagingView() {
  const canvas = $("canvasImgView");
  if (!canvas) return;
  const m = imagingSliceMatrix();
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  if (!m) {
    ctx.font = "13px monospace";
    ctx.fillStyle = "#94a3b8";
    ctx.fillText(t("imgEmpty"), 16, 30);
    drawWatermark(ctx, w, h);
    return;
  }
  const rows = m.length;
  const cols = m[0].length;
  let lo = Infinity, hi = -Infinity;
  for (const row of m) for (const v of row) { if (v < lo) lo = v; if (v > hi) hi = v; }
  const span = hi > lo ? hi - lo : 1;
  const cmap = $("selImgColormap")?.value || "viridis";
  const off = document.createElement("canvas");
  off.width = cols; off.height = rows;
  const octx = off.getContext("2d");
  const img = octx.createImageData(cols, rows);
  for (let j = 0; j < rows; j++) {
    for (let i = 0; i < cols; i++) {
      const [r, g, b] = imagingColor(cmap, (m[j][i] - lo) / span);
      const p = (j * cols + i) * 4;
      img.data[p] = r; img.data[p + 1] = g; img.data[p + 2] = b; img.data[p + 3] = 255;
    }
  }
  octx.putImageData(img, 0, 0);
  // keep the square aspect, centered
  const side = Math.min(w - 24, h - 24);
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(off, (w - side) / 2, (h - side) / 2, side, side);
  if (lastImaging.mode === "compton2d") drawComptonSourceMarkers(ctx, (w - side) / 2, (h - side) / 2, side);
  ctx.font = "11px monospace";
  ctx.fillStyle = "#94a3b8";
  ctx.fillText(`${cols}×${rows} · [${lo.toPrecision(4)}, ${hi.toPrecision(4)}]`, 8, h - 8);
  drawWatermark(ctx, w, h);
}

/** True source positions of the compton2d demo as crosses on a square image of `side` px. */
function drawComptonSourceMarkers(ctx, x0, y0, side) {
  const r = lastImaging;
  const fov = r.fov_mm || 80;
  ctx.strokeStyle = "#f8fafc";
  ctx.lineWidth = 1.5;
  ctx.font = "11px monospace";
  ctx.fillStyle = "#f8fafc";
  (r.sources || []).forEach((s, k) => {
    const x = x0 + ((s.x_mm + fov / 2) / fov) * side;
    const y = y0 + ((s.y_mm + fov / 2) / fov) * side;
    ctx.beginPath();
    ctx.moveTo(x - 7, y); ctx.lineTo(x - 3, y); ctx.moveTo(x + 3, y); ctx.lineTo(x + 7, y);
    ctx.moveTo(x, y - 7); ctx.lineTo(x, y - 3); ctx.moveTo(x, y + 3); ctx.lineTo(x, y + 7);
    ctx.stroke();
    ctx.fillText(`S${k + 1}`, x + 9, y - 6);
  });
}

/** Right-hand compton2d panel: single-pass cone back-projection + ARM histogram inset. */
function drawComptonBackprojection() {
  const canvas = $("canvasImgProfiles");
  if (!canvas || !lastImaging?.backprojection) return;
  const r = lastImaging;
  const n = r.dims[0];
  const bp = r.backprojection;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  let lo = Infinity, hi = -Infinity;
  for (const v of bp) { if (v < lo) lo = v; if (v > hi) hi = v; }
  const span = hi > lo ? hi - lo : 1;
  const cmap = $("selImgColormap")?.value || "viridis";
  const off = document.createElement("canvas");
  off.width = n; off.height = n;
  const octx = off.getContext("2d");
  const img = octx.createImageData(n, n);
  for (let k = 0; k < n * n; k++) {
    const [cr, cg, cb] = imagingColor(cmap, (bp[k] - lo) / span);
    img.data[4 * k] = cr; img.data[4 * k + 1] = cg; img.data[4 * k + 2] = cb; img.data[4 * k + 3] = 255;
  }
  octx.putImageData(img, 0, 0);
  const side = Math.min(w * 0.58, h - 24);
  const x0 = 12, y0 = (h - side) / 2;
  ctx.imageSmoothingEnabled = false;
  ctx.drawImage(off, x0, y0, side, side);
  drawComptonSourceMarkers(ctx, x0, y0, side);
  // ARM histogram
  const arm = r.arm || {};
  const c = arm.centers_deg || [];
  const cnt = arm.counts || [];
  const ax = x0 + side + 28, aw = w - ax - 12, ay = y0 + 20, ah = side - 50;
  if (c.length && aw > 60) {
    const cmax = Math.max(1, ...cnt);
    ctx.strokeStyle = "rgba(148,163,184,0.3)";
    ctx.strokeRect(ax, ay, aw, ah);
    ctx.fillStyle = "#fbbf24";
    const bw = aw / c.length;
    cnt.forEach((v, i) => {
      const bh = (v / cmax) * ah;
      ctx.fillRect(ax + i * bw, ay + ah - bh, Math.max(1, bw - 0.5), bh);
    });
    ctx.font = "11px monospace";
    ctx.fillStyle = "#e2e8f0";
    ctx.fillText(t("imgArmTitle"), ax, ay - 6);
    ctx.fillStyle = "#94a3b8";
    ctx.fillText(`${c[0].toFixed(0)}°`, ax, ay + ah + 14);
    ctx.fillText(`+${c[c.length - 1].toFixed(0)}°`, ax + aw - 28, ay + ah + 14);
    if (arm.fwhm_deg != null) {
      ctx.fillStyle = "#fbbf24";
      ctx.fillText(`FWHM ${Number(arm.fwhm_deg).toFixed(1)}°`, ax + 4, ay + 14);
    }
  }
  drawWatermark(ctx, w, h);
}

function drawImagingProfiles() {
  if (lastImaging?.mode === "compton2d") {
    drawComptonBackprojection();
    return;
  }
  const canvas = $("canvasImgProfiles");
  if (!canvas) return;
  const m = imagingSliceMatrix();
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 58, right: 20, top: 20, bottom: 30 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  drawGrid(ctx, pad, plotW, plotH);
  if (!m) {
    ctx.font = "13px monospace";
    ctx.fillStyle = "#94a3b8";
    ctx.fillText(t("imgEmpty"), pad.left + 8, pad.top + 20);
    drawWatermark(ctx, w, h);
    return;
  }
  const rows = m.length, cols = m[0].length;
  const rowMean = m.map((row) => row.reduce((a, b) => a + b, 0) / cols);
  const colMean = new Array(cols).fill(0);
  for (const row of m) row.forEach((v, i) => { colMean[i] += v; });
  for (let i = 0; i < cols; i++) colMean[i] /= rows;
  const all = rowMean.concat(colMean);
  const lo = Math.min(...all), hi = Math.max(...all);
  const span = hi > lo ? hi - lo : 1;
  const line = (vals, color) => {
    ctx.strokeStyle = color;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    vals.forEach((v, i) => {
      const x = pad.left + (i / Math.max(1, vals.length - 1)) * plotW;
      const y = pad.top + plotH - ((v - lo) / span) * plotH;
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    });
    ctx.stroke();
  };
  line(rowMean, "#fbbf24");
  line(colMean, "#38bdf8");
  ctx.font = "11px monospace";
  ctx.fillStyle = "#fbbf24";
  ctx.fillText(t("imgAxisRow"), pad.left + 4, pad.top + 12);
  ctx.fillStyle = "#38bdf8";
  ctx.fillText(t("imgAxisCol"), pad.left + 4, pad.top + 26);
  ctx.fillStyle = "#94a3b8";
  ctx.fillText(`[${lo.toPrecision(4)}, ${hi.toPrecision(4)}]`, w - 130, h - 10);
  drawWatermark(ctx, w, h);
}

function renderImagingSummary() {
  const box = $("imgMetrics");
  if (!box) return;
  if (!lastImaging) {
    box.innerHTML = `<div class="metric-card"><span>${escapeHtml(t("imgEmpty"))}</span></div>`;
    return;
  }
  const r = lastImaging;
  const dims = (r.dims || []).join(" × ");
  const st = r.stats || {};
  const stats = st.count ? `${Number(st.min).toPrecision(4)} / ${Number(st.mean).toPrecision(4)} / ${Number(st.max).toPrecision(4)}` : "—";
  let cards = `
    <div class="metric-card"><span>${escapeHtml(t("imgMetricDims"))}</span><strong>${escapeHtml(dims)}</strong></div>
    <div class="metric-card"><span>${escapeHtml(t("imgMetricStats"))}</span><strong>${stats}</strong></div>
    <div class="metric-card"><span>${escapeHtml(t("imgMetricIterations"))}</span><strong>${r.iterations_done ?? r.extra?.iterations_done ?? "—"}</strong></div>`;
  if (r.mode === "muon3d") {
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricMuons"))}</span><strong>${(r.tracks_total ?? 0).toLocaleString()} / ${(r.vertices ?? 0).toLocaleString()}</strong></div>`;
  } else if (r.mode === "compton2d") {
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricCones"))}</span><strong>${(r.events_accepted ?? 0).toLocaleString()}</strong><small>${(r.events_generated ?? 0).toLocaleString()} ${escapeHtml(t("imgMetricGenerated"))}</small></div>`;
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricArm"))}</span><strong>${r.arm?.fwhm_deg != null ? Number(r.arm.fwhm_deg).toFixed(1) + "°" : "—"}</strong><small>σθ ${Number(r.angular_sigma_deg ?? NaN).toFixed(1)}°</small></div>`;
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricPeakErr"))}</span><strong>${Number(r.peak?.nearest_source_mm ?? NaN).toFixed(1)} mm</strong><small>${Number(r.pixel_mm ?? NaN).toFixed(1)} mm/px</small></div>`;
  } else {
    const p = r.metrics?.psnr_db, s = r.metrics?.ssim;
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricPsnr"))}</span><strong>${p != null ? Number(p).toFixed(2) : "—"}</strong></div>`;
    cards += `<div class="metric-card"><span>${escapeHtml(t("imgMetricSsim"))}</span><strong>${s != null ? Number(s).toFixed(4) : "—"}</strong></div>`;
  }
  box.innerHTML = cards;
}

function exportImagingCsv() {
  const m = imagingSliceMatrix();
  if (!m) return;
  const lines = ["row,col,value"];
  m.forEach((row, j) => row.forEach((v, i) => lines.push(`${j},${i},${v}`)));
  downloadBlob("detforge_imaging_slice.csv", lines.join("\n"), "text/csv;charset=utf-8");
}

var IMG_MODE_SIZE = { osem2d: [64, 256], fbp2d: [64, 256], muon3d: [24, 40], compton2d: [40, 64] };
var imgLastMode = null;

function syncImagingMode() {
  const mode = $("selImgMode")?.value || "osem2d";
  const muon = mode === "muon3d";
  const compton = mode === "compton2d";
  $("imgMuonCtrls")?.classList.toggle("hidden", !muon);
  $("imgComptonCtrls")?.classList.toggle("hidden", !compton);
  const [defN, maxN] = IMG_MODE_SIZE[mode] || [64, 256];
  const nIn = $("numImgN");
  if (nIn) {
    nIn.max = String(maxN);
    // each mode has its own grid limit: reset the size when the mode changes or the
    // current value is out of range (muon3d caps at 40, compton2d at 64)
    if (imgLastMode !== mode || Number(nIn.value) > maxN) nIn.value = String(defN);
  }
  imgLastMode = mode;
  const angIn = $("numImgAngles");
  if (angIn) angIn.disabled = muon || compton;
  const filIn = $("selImgFilter");
  if (filIn) filIn.disabled = muon || compton;
  const metIn = $("selImgMethod");
  if (metIn) metIn.disabled = muon || compton;
  const subIn = $("numImgSubsets");
  if (subIn) subIn.disabled = muon || compton;
  const vt = $("imgViewTitle");
  if (vt) vt.textContent = t(compton ? "imgViewTitleCompton" : "imgViewTitle");
  const pt = $("imgProfilesTitle");
  if (pt) pt.textContent = t(compton ? "imgProfilesTitleCompton" : "imgProfilesTitle");
}

async function runImagingStudyFromCsv(csvText, filename) {
  const mode = $("selImgMode")?.value || "osem2d";
  const req = imagingRequestFromUi();
  if (mode === "compton2d") req.compton_csv = csvText;
  else if (mode === "muon3d") req.muon_csv = csvText;
  else req.sinogram_csv = csvText;
  $("imgStatus").textContent = t("imgMsgRunning");
  const isLatest = claimRun("imaging");
  try {
    const res = await fetch("/api/imaging", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastImaging = data;
    const dims = data.dims || [];
    const maxSlice = dims.length === 3 ? Math.max(0, dims[2] - 1) : 0;
    const rng = $("rngImgSlice");
    if (rng) { rng.max = String(maxSlice); rng.value = "0"; }
    const lbl = $("imgSliceLabel");
    if (lbl) lbl.textContent = `0 / ${maxSlice}`;
    const axSel = $("selImgAxis");
    if (axSel) axSel.disabled = dims.length !== 3;
    renderImagingSummary();
    drawImagingView();
    drawImagingProfiles();
    $("imgStatus").textContent = `${t("imgMsgUploadedDone")} (${filename})`;
  } catch (err) {
    if (!isLatest()) return;
    $("imgStatus").textContent = `${tf("errOf", { what: t("tabImaging") })}: ${err.message}`;
  }
}

async function runImagingImportRoot() {
  const rootPath = ($("inpImgRootPath")?.value || "").trim();
  if (!rootPath) {
    $("imgStatus").textContent = t("imgRootNeedPath");
    return;
  }
  const req = imagingRequestFromUi();
  req.root_path = rootPath;
  $("imgStatus").textContent = t("imgMsgRunning");
  const isLatest = claimRun("imaging");
  try {
    const res = await fetch("/api/imaging/import-root", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastImaging = data;
    const dims = data.dims || [];
    const maxSlice = dims.length === 3 ? Math.max(0, dims[2] - 1) : 0;
    const rng = $("rngImgSlice");
    if (rng) { rng.max = String(maxSlice); rng.value = "0"; }
    const lbl = $("imgSliceLabel");
    if (lbl) lbl.textContent = `0 / ${maxSlice}`;
    const axSel = $("selImgAxis");
    if (axSel) axSel.disabled = dims.length !== 3;
    renderImagingSummary();
    drawImagingView();
    drawImagingProfiles();
    $("imgStatus").textContent = `${t("imgMsgRootDone")} (${data.root_object || rootPath})`;
  } catch (err) {
    if (!isLatest()) return;
    $("imgStatus").textContent = `${tf("errOf", { what: t("tabImaging") })}: ${err.message}`;
  }
}

async function runImagingStudy() {
  const req = imagingRequestFromUi();
  $("imgStatus").textContent = t("imgMsgRunning");
  const isLatest = claimRun("imaging");
  try {
    const res = await fetch("/api/imaging", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastImaging = data;
    const dims = data.dims || [];
    const maxSlice = dims.length === 3 ? Math.max(0, dims[2] - 1) : 0;
    const rng = $("rngImgSlice");
    if (rng) { rng.max = String(maxSlice); rng.value = "0"; }
    const lbl = $("imgSliceLabel");
    if (lbl) lbl.textContent = `0 / ${maxSlice}`;
    const axSel = $("selImgAxis");
    if (axSel) axSel.disabled = dims.length !== 3;
    renderImagingSummary();
    drawImagingView();
    drawImagingProfiles();
    const extra = data.mode === "muon3d"
      ? `${(data.tracks_total ?? 0).toLocaleString()} tracks · ${(data.vertices ?? 0).toLocaleString()} PoCA`
      : data.mode === "compton2d"
        ? `${(data.events_accepted ?? 0).toLocaleString()} cones · ARM ${Number(data.arm?.fwhm_deg ?? NaN).toFixed(1)}°`
        : `PSNR ${Number(data.metrics?.psnr_db ?? NaN).toFixed(2)} dB`;
    $("imgStatus").textContent = `${t("imgMsgDone")} · ${extra}`;
  } catch (err) {
    if (!isLatest()) return;
    $("imgStatus").textContent = `${tf("errOf", { what: t("tabImaging") })}: ${err.message}`;
  }
}

// === Radiation & Ageing: POST /api/radiation (df-radiation + df-optics) ===
let lastRadiation = null;
const DEFAULT_RAD_PROFILE_TEXT = [
  "# duration_days, flux_cm2_s, dose_rate_gy_s, temp_K",
  "335, 80, 1.5e-4, 293",
  "30.25, 0, 0, 353",
  "335, 80, 1.5e-4, 293",
  "30.25, 0, 0, 353",
  "335, 80, 1.5e-4, 293",
  "30.25, 0, 0, 353",
  "335, 80, 1.5e-4, 293",
  "30.25, 0, 0, 353",
  "335, 80, 1.5e-4, 293",
  "30.25, 0, 0, 353",
].join("\n");

function resetRadProfile() {
  const ta = $("txtRadProfile");
  if (ta) ta.value = DEFAULT_RAD_PROFILE_TEXT;
}

function appendRadProfileStep() {
  const ta = $("txtRadProfile");
  if (!ta) return;
  const cur = ta.value.trimEnd();
  ta.value = (cur ? `${cur}\n` : "") + "180, 80, 1.5e-4, 293";
}

function loadRadPreset5yr() {
  if ($("selRadScint")) $("selRadScint").value = "lyso";
  if ($("selRadParticle")) $("selRadParticle").value = "neutron1mev";
  if ($("numRadAlpha")) $("numRadAlpha").value = "0.08";
  if ($("numRadTau")) $("numRadTau").value = "5e7";
  if ($("numRadEa")) $("numRadEa").value = "0.5";
  if ($("numRadSigma")) $("numRadSigma").value = "2e-5";
  if ($("numRadKly")) $("numRadKly").value = "3e-5";
  if ($("numRadPathCm")) $("numRadPathCm").value = "2.0";
  if ($("numRadLce0")) $("numRadLce0").value = "0.65";
  if ($("numRadRes0")) $("numRadRes0").value = "10.0";
  if ($("numRadCtr0")) $("numRadCtr0").value = "180";
  if ($("numRadEolDcr")) $("numRadEolDcr").value = "1000";
  if ($("numRadEolLce")) $("numRadEolLce").value = "0.50";
  if ($("numRadEolRes")) $("numRadEolRes").value = "15.0";
  if ($("numRadEolCtr")) $("numRadEolCtr").value = "270";
  resetRadProfile();
  runRadiationStudy();
}

function parseRadiationProfile() {
  const raw = ($("txtRadProfile")?.value || "").trim();
  const steps = [];
  for (const ln of raw.split(/\r?\n/)) {
    const s = ln.trim();
    if (!s || s.startsWith("#") || s.startsWith("%")) continue;
    const nums = s.replace(/[,;\t]+/g, " ").split(/\s+/).map(Number).filter(Number.isFinite);
    if (nums.length >= 4) {
      steps.push({
        duration_days: nums[0],
        flux_cm2_s: nums[1],
        dose_rate_gy_s: nums[2],
        t_k: nums[3],
      });
    }
  }
  return steps;
}

function radiationRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  const steps = parseRadiationProfile();
  if (!steps.length) throw new Error(t("radErrEmptyProfile"));
  return {
    scintillator: $("selRadScint")?.value || "lyso",
    particle: $("selRadParticle")?.value || "neutron1mev",
    steps,
    substeps_per_step: 6,
    alpha_ref: num("numRadAlpha", 0.08),
    annealing_tau_ref_s: num("numRadTau", 5e7),
    annealing_ea_ev: num("numRadEa", 0.5),
    sigma_peak_per_gy: num("numRadSigma", 2e-5),
    ly_loss_coeff_per_gy: num("numRadKly", 3e-5),
    crystal_path_cm: num("numRadPathCm", 2.0),
    pristine_lce: num("numRadLce0", 0.65),
    pristine_energy_res_fwhm_pct: num("numRadRes0", 10.0),
    pristine_ctr_ps: num("numRadCtr0", 180.0),
    eol: {
      max_dcr_hz: num("numRadEolDcr", 1000) * 1000.0,
      min_lce_ratio: num("numRadEolLce", 0.50),
      max_energy_res_fwhm_pct: num("numRadEolRes", 15.0),
      max_ctr_ps: num("numRadEolCtr", 270.0),
    },
  };
}

function renderRadiationSummary() {
  const box = $("radMetrics");
  const banner = $("radEolBanner");
  if (!box) return;
  if (!lastRadiation) {
    box.innerHTML = `<div class="metric-card"><span>${escapeHtml(t("radEmpty"))}</span></div>`;
    if (banner) banner.classList.add("hidden");
    return;
  }
  const s = lastRadiation.summary;
  const eol = lastRadiation.eol;
  if (banner) {
    banner.classList.remove("hidden");
    if (eol.exceeded) {
      banner.style.background = "var(--bad-bg)";
      banner.style.borderColor = "var(--bad-border)";
      banner.style.color = "var(--bad-fg)";
      banner.textContent = tf("radEolBreach", {
        metric: eol.first_breach_metric || "?",
        years: Number(eol.first_breach_years ?? 0).toFixed(2),
        days: Number(eol.first_breach_days ?? 0).toFixed(0),
      });
    } else {
      banner.style.background = "var(--ok-bg)";
      banner.style.borderColor = "var(--ok-border)";
      banner.style.color = "var(--ok-fg)";
      banner.textContent = tf("radEolOk", {
        years: Number(s.total_years).toFixed(2),
      });
    }
  }
  const eolShort = eol.exceeded
    ? `⚠ ${escapeHtml(eol.first_breach_metric || "")} @ ${Number(eol.first_breach_years ?? 0).toFixed(2)} ${escapeHtml(t("radAxisYears"))}`
    : "✓ OK";
  box.innerHTML = `
    <div class="metric-card"><span>${escapeHtml(t("radMetricDcr"))}</span><strong>${(s.final_dcr_hz * 1e-3).toFixed(1)} kHz</strong><small>t=0: ${(s.pristine_dcr_hz * 1e-3).toFixed(1)} kHz · ΔV_bd ${s.final_vbd_shift_mv.toFixed(1)} mV</small></div>
    <div class="metric-card"><span>${escapeHtml(t("radMetricLce"))}</span><strong>${(s.final_lce * 100).toFixed(1)}% (${(s.final_lce_ratio * 100).toFixed(1)}%)</strong><small>LY ${(s.final_ly_ratio * 100).toFixed(1)}% · Tx ${(s.final_transmission_ratio * 100).toFixed(1)}% · PDE ${(s.final_pde_ratio * 100).toFixed(1)}%</small></div>
    <div class="metric-card"><span>${escapeHtml(t("radMetricRes"))}</span><strong>${s.final_energy_res_fwhm_pct.toFixed(2)}%</strong><small>t=0: ${s.pristine_energy_res_fwhm_pct.toFixed(2)}% · Δμ ${s.final_delta_mu_per_cm.toFixed(4)} cm⁻¹</small></div>
    <div class="metric-card"><span>${escapeHtml(t("radMetricCtr"))}</span><strong>${s.final_ctr_ps.toFixed(1)} ps</strong><small>t=0: ${s.pristine_ctr_ps.toFixed(1)} ps · L_abs ${s.aged_absorption_length_um.toFixed(1)} µm</small></div>
    <div class="metric-card"><span>${escapeHtml(t("radMetricEol"))}</span><strong style="color:${eol.exceeded ? "var(--bad-accent)" : "var(--ok-accent)"}">${eolShort}</strong><small>D_eff ${s.eff_dose_gy.toFixed(0)} Gy · Φ_eff ${s.eff_phi_eq_cm2.toExponential(2)}</small></div>`;
}

function drawRadiationCurve(canvasId, xs, curves, yUnit, thresholdVal, minZero = true) {
  const c = $(canvasId);
  if (!c) return;
  const { ctx, w, h } = prepCanvas(c);
  const pad = { left: 56, right: 18, top: 16, bottom: 28 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);
  if (!xs?.length || !curves?.length) {
    drawGrid(ctx, pad, plotW, plotH);
    ctx.font = "12px monospace";
    ctx.fillStyle = "#94a3b8";
    ctx.fillText(t("radEmpty"), pad.left + 8, pad.top + 20);
    drawWatermark(ctx, w, h);
    return;
  }
  const allY = [];
  for (const crv of curves) for (const v of crv.ys) if (Number.isFinite(v)) allY.push(v);
  if (Number.isFinite(thresholdVal) && thresholdVal > 0) allY.push(thresholdVal);
  const rawLo = minZero ? Math.min(0, ...allY) : Math.min(...allY) * 0.92;
  const rawHi = Math.max(1e-6, ...allY) * 1.12;
  const ySc = niceScale(rawLo, rawHi, 5);
  const yMin = ySc.niceMin;
  const yMax = Math.max(yMin + 1e-6, ySc.niceMax);
  const xMin = xs[0];
  const xMax = Math.max(xMin + 1e-6, xs[xs.length - 1]);
  drawNiceYAxis(ctx, pad, plotW, plotH, yMin, yMax, yUnit, 5);
  drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, t("radAxisYears"), 6);

  const mx = (v) => pad.left + ((v - xMin) / (xMax - xMin)) * plotW;
  const my = (v) => pad.top + plotH - ((v - yMin) / (yMax - yMin)) * plotH;

  if (Number.isFinite(thresholdVal) && thresholdVal > 0 && thresholdVal >= yMin && thresholdVal <= yMax) {
    const yt = my(thresholdVal);
    ctx.save();
    ctx.strokeStyle = "rgba(239, 68, 68, 0.85)";
    ctx.setLineDash([6, 4]);
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    ctx.moveTo(pad.left, yt);
    ctx.lineTo(pad.left + plotW, yt);
    ctx.stroke();
    ctx.restore();
  }

  for (const crv of curves) {
    ctx.save();
    ctx.strokeStyle = crv.color;
    ctx.lineWidth = crv.lw || 2.0;
    if (crv.dash) ctx.setLineDash(crv.dash);
    ctx.beginPath();
    crv.ys.forEach((v, i) => {
      const x = mx(xs[i]);
      const y = my(v);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.stroke();
    ctx.restore();
  }
  drawWatermark(ctx, w, h);
}

function drawRadiationPlots() {
  if (!lastRadiation) {
    for (const id of ["canvasRadDcr", "canvasRadLce", "canvasRadRes", "canvasRadCtr"]) {
      drawRadiationCurve(id, null, null, "", 0, true);
    }
    return;
  }
  const ser = lastRadiation.series;
  const th = lastRadiation.eol?.thresholds || {};
  const xs = ser.t_years;
  drawRadiationCurve(
    "canvasRadDcr",
    xs,
    [{ ys: ser.dcr_hz.map((v) => v * 1e-3), color: "#f59e0b", lw: 2.2 }],
    "kHz",
    (th.max_dcr_hz || 0) * 1e-3,
    true
  );
  drawRadiationCurve(
    "canvasRadLce",
    xs,
    [
      { ys: ser.lce_ratio, color: "#38bdf8", lw: 2.2 },
      { ys: ser.ly_ratio, color: "#10b981", lw: 1.5, dash: [5, 3] },
      { ys: ser.pde_ratio, color: "#ec4899", lw: 1.5, dash: [3, 3] },
    ],
    "ratio",
    th.min_lce_ratio || 0,
    true
  );
  drawRadiationCurve(
    "canvasRadRes",
    xs,
    [{ ys: ser.energy_res_fwhm_pct, color: "#38bdf8", lw: 2.2 }],
    "%",
    th.max_energy_res_fwhm_pct || 0,
    false
  );
  drawRadiationCurve(
    "canvasRadCtr",
    xs,
    [{ ys: ser.ctr_ps, color: "#ec4899", lw: 2.2 }],
    "ps",
    th.max_ctr_ps || 0,
    false
  );
}

function exportRadiationCsv() {
  const ser = lastRadiation?.series;
  if (!ser?.t_days?.length) return;
  const header = "t_days,t_years,t_k,eff_phi_eq_cm2,eff_dose_gy,dcr_hz,lce,lce_ratio,ly_ratio,pde_ratio,energy_res_fwhm_pct,ctr_ps,delta_mu_per_cm";
  const rows = [header];
  for (let i = 0; i < ser.t_days.length; i++) {
    rows.push([
      ser.t_days[i], ser.t_years[i], ser.t_k[i], ser.eff_phi_eq_cm2[i], ser.eff_dose_gy[i],
      ser.dcr_hz[i], ser.lce[i], ser.lce_ratio[i], ser.ly_ratio[i], ser.pde_ratio[i],
      ser.energy_res_fwhm_pct[i], ser.ctr_ps[i], ser.delta_mu_per_cm[i],
    ].join(","));
  }
  downloadBlob("detforge_radiation_aging.csv", rows.join("\n") + "\n", "text/csv;charset=utf-8");
}

async function runRadiationStudy() {
  const statusEl = $("radStatus");
  if (statusEl) statusEl.textContent = t("radMsgRunning");
  const isLatest = claimRun("radiation");
  try {
    const req = radiationRequestFromUi();
    const res = await fetch("/api/radiation", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastRadiation = data;
    renderRadiationSummary();
    drawRadiationPlots();
    if (statusEl) {
      const s = data.summary;
      statusEl.textContent = `${t("radMsgDone")} · ${data.scintillator} · ${s.total_years.toFixed(1)} ${t("radAxisYears")}`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabRadiation") })}: ${err.message}`;
  }
}

// === Neutron & PSD: POST /api/neutron (df-neutron) ===
let lastNeutron = null;
const DEFAULT_NEUT_FOM_N = "0.43, 0.45, 0.44, 0.46, 0.42, 0.44, 0.47, 0.43, 0.45, 0.46, 0.44, 0.41, 0.45, 0.43, 0.46, 0.44";
const DEFAULT_NEUT_FOM_G = "0.06, 0.08, 0.07, 0.09, 0.05, 0.07, 0.08, 0.06, 0.07, 0.09, 0.06, 0.08, 0.07, 0.06, 0.08, 0.07";

function loadNeutronFomDemo() {
  if ($("txtNeutFomN")) $("txtNeutFomN").value = DEFAULT_NEUT_FOM_N;
  if ($("txtNeutFomG")) $("txtNeutFomG").value = DEFAULT_NEUT_FOM_G;
}

function parseNeutronNumbers(raw) {
  return String(raw || "")
    .replace(/[,;\t]+/g, " ")
    .split(/\s+/)
    .map((s) => s.trim())
    .filter(Boolean)
    .map(Number)
    .filter(Number.isFinite);
}

function syncNeutronMode() {
  const mode = $("selNeutMode")?.value || "psd_density";
  const isPsd = mode === "psd_density";
  const isFom = mode === "fom";
  const isMod = mode === "moderator_scan";
  const psdEl = $("neutPsdCtrls");
  const modEl = $("neutModCtrls");
  const fomEl = $("neutFomCard");
  if (psdEl) {
    psdEl.classList.toggle("hidden", !isPsd);
    psdEl.style.display = isPsd ? "inline-flex" : "none";
  }
  if (modEl) {
    modEl.classList.toggle("hidden", !isMod);
    modEl.style.display = isMod ? "inline-flex" : "none";
  }
  if (fomEl) fomEl.classList.toggle("hidden", !isFom);
  const custEl = $("neutCustomSigma");
  const isCust = isMod && ($("selNeutMat")?.value === "custom");
  if (custEl) {
    custEl.classList.toggle("hidden", !isCust);
    custEl.style.display = isCust ? "inline-flex" : "none";
  }
  const mainT = $("neutMainTitle");
  const sideT = $("neutSideTitle");
  if (mainT) mainT.textContent = t(isPsd ? "neutMainTitlePsd" : isFom ? "neutMainTitleFom" : "neutMainTitleMod");
  if (sideT) sideT.textContent = t(isPsd ? "neutSideTitlePsd" : isFom ? "neutSideTitleFom" : "neutSideTitleMod");
}

function neutronRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  const mode = $("selNeutMode")?.value || "psd_density";
  const req = {
    mode,
    seed: Math.max(0, Math.round(num("numNeutSeed", 42))),
  };
  if (mode === "psd_density") {
    req.events = Math.round(num("numNeutEvents", 2000));
    req.noise_sigma = num("numNeutNoise", 0.05);
    req.e_min_mev = num("numNeutEMin", 0.5);
    req.e_max_mev = num("numNeutEMax", 5.0);
    req.e_bins = Math.round(num("numNeutEBins", 48));
    req.ratio_bins = Math.round(num("numNeutRBins", 48));
  } else if (mode === "fom") {
    if (!$("txtNeutFomN")?.value?.trim() && !$("txtNeutFomG")?.value?.trim()) {
      loadNeutronFomDemo();
    }
    req.neutron_values = parseNeutronNumbers($("txtNeutFomN")?.value);
    req.gamma_values = parseNeutronNumbers($("txtNeutFomG")?.value);
  } else {
    req.material = $("selNeutMat")?.value || "hdpe";
    req.sigma_s = num("numNeutSigmaS", 0.05);
    req.sigma_a = num("numNeutSigmaA", 0.002);
    req.d_min_cm = num("numNeutDMin", 0.0);
    req.d_max_cm = num("numNeutDMax", 50.0);
    req.d_points = Math.round(num("numNeutDPoints", 40));
    req.e0_mev = num("numNeutE0", 2.0);
  }
  return req;
}

function renderNeutronSummary() {
  const box = $("neutMetrics");
  if (!box) return;
  if (!lastNeutron) {
    box.innerHTML = `<div class="metric-card"><span>${escapeHtml(t("neutEmpty"))}</span></div>`;
    return;
  }
  const d = lastNeutron;
  if (d.mode === "psd_density") {
    const nc = d.classes?.neutron || {};
    const gc = d.classes?.gamma || {};
    const h = d.histogram || {};
    const fomTxt = d.fom != null ? Number(d.fom).toFixed(3) : t("neutFomUndefined");
    box.innerHTML = `
      <div class="metric-card"><span>${escapeHtml(t("neutMetricFom"))}</span><strong>${escapeHtml(fomTxt)}</strong><small>EJ-309 vs CLYC · seed=${d.seed}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricNeutron"))}</span><strong>${Number(nc.mean_ratio ?? 0).toFixed(4)} ± ${Number(nc.std_ratio ?? 0).toFixed(4)}</strong><small>${escapeHtml(nc.source || "ej309")} · N=${nc.events ?? 0}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricGamma"))}</span><strong>${Number(gc.mean_ratio ?? 0).toFixed(4)} ± ${Number(gc.std_ratio ?? 0).toFixed(4)}</strong><small>${escapeHtml(gc.source || "clyc")} · N=${gc.events ?? 0}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricEvents"))}</span><strong>${h.width ?? 0} × ${h.height ?? 0}</strong><small>${((nc.events ?? 0) + (gc.events ?? 0)).toLocaleString()} ev</small></div>`;
  } else if (d.mode === "fom") {
    const nc = d.neutron || {};
    const gc = d.gamma || {};
    const fomTxt = d.fom != null ? Number(d.fom).toFixed(4) : t("neutFomUndefined");
    box.innerHTML = `
      <div class="metric-card"><span>${escapeHtml(t("neutMetricFom"))}</span><strong>${escapeHtml(fomTxt)}</strong><small>|μ_n − μ_g| / (FWHM_n + FWHM_g)</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricNeutron"))}</span><strong>${Number(nc.mean ?? 0).toFixed(4)} ± ${Number(nc.std ?? 0).toFixed(4)}</strong><small>FWHM=${Number(nc.fwhm ?? 0).toFixed(4)} · N=${nc.count ?? 0}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricGamma"))}</span><strong>${Number(gc.mean ?? 0).toFixed(4)} ± ${Number(gc.std ?? 0).toFixed(4)}</strong><small>FWHM=${Number(gc.fwhm ?? 0).toFixed(4)} · N=${gc.count ?? 0}</small></div>`;
  } else {
    const rows = d.rows || [];
    const last = rows[rows.length - 1] || {};
    box.innerHTML = `
      <div class="metric-card"><span>${escapeHtml(t("neutMetricFlux"))}</span><strong>${Number(last.thermal_flux ?? 0).toFixed(4)}</strong><small>${escapeHtml(d.material)} · d=${Number(last.d_cm ?? 0).toFixed(1)} cm</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricLambda"))}</span><strong>${Number(last.diffusion_length_cm ?? 0).toFixed(2)} cm</strong><small>Σ_s=${Number(d.sigma_s ?? 0).toPrecision(3)} · Σ_a=${Number(d.sigma_a ?? 0).toPrecision(3)} cm⁻¹</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricAge"))}</span><strong>${Number(last.fermi_age_cm2 ?? 0).toFixed(2)} cm²</strong><small>N=${rows.length}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("neutMetricMcMean"))}</span><strong>${Number(last.mc_mean_energy_mev ?? 0).toFixed(4)} / ${Number(last.analytic_mean_energy_mev ?? 0).toFixed(4)} MeV</strong><small>Δ=${(Number(last.mc_rel_err ?? 0) * 100).toFixed(2)}%</small></div>`;
  }
}

function drawNeutronEmpty(canvasId) {
  const c = $(canvasId);
  if (!c) return;
  const { ctx, w, h } = prepCanvas(c);
  const pad = { left: 56, right: 18, top: 18, bottom: 30 };
  drawGrid(ctx, pad, Math.max(20, w - pad.left - pad.right), Math.max(20, h - pad.top - pad.bottom));
  ctx.font = "12px monospace";
  ctx.fillStyle = "#94a3b8";
  ctx.fillText(t("neutEmpty"), pad.left + 8, pad.top + 20);
  drawWatermark(ctx, w, h);
}

function drawNeutronPlots() {
  if (!lastNeutron) {
    drawNeutronEmpty("canvasNeutMain");
    drawNeutronEmpty("canvasNeutSide");
    return;
  }
  const d = lastNeutron;
  if (d.mode === "psd_density") {
    const hObj = d.histogram;
    const cMain = $("canvasNeutMain");
    if (cMain && hObj?.width && hObj?.height) {
      const { ctx, w, h } = prepCanvas(cMain);
      const pad = { left: 56, right: 18, top: 18, bottom: 32 };
      const plotW = Math.max(20, w - pad.left - pad.right);
      const plotH = Math.max(20, h - pad.top - pad.bottom);
      ctx.fillStyle = "#0b1220";
      ctx.fillRect(0, 0, w, h);
      const nx = hObj.width, ny = hObj.height;
      const nArr = hObj.neutron || [], gArr = hObj.gamma || [];
      let maxVal = 1;
      for (let k = 0; k < nx * ny; k++) {
        maxVal = Math.max(maxVal, nArr[k] || 0, gArr[k] || 0);
      }
      const cw = plotW / nx, ch = plotH / ny;
      for (let j = 0; j < ny; j++) {
        for (let i = 0; i < nx; i++) {
          const nv = nArr[j * nx + i] || 0;
          const gv = gArr[j * nx + i] || 0;
          if (nv === 0 && gv === 0) continue;
          const fn = Math.sqrt(nv / maxVal);
          const fg = Math.sqrt(gv / maxVal);
          const r = Math.min(255, Math.round(15 + 240 * fg + 30 * fn));
          const g = Math.min(255, Math.round(23 + 150 * fg + 185 * fn));
          const b = Math.min(255, Math.round(38 + 20 * fg + 215 * fn));
          ctx.fillStyle = `rgb(${r},${g},${b})`;
          ctx.fillRect(pad.left + i * cw, pad.top + (ny - 1 - j) * ch, Math.ceil(cw), Math.ceil(ch));
        }
      }
      ctx.strokeStyle = "#475569";
      ctx.strokeRect(pad.left, pad.top, plotW, plotH);
      const eEdges = hObj.e_edges || [0, 1];
      const rEdges = hObj.ratio_edges || [0, 1];
      drawNiceXAxis(ctx, pad, plotW, plotH, eEdges[0], eEdges[eEdges.length - 1], t("neutAxisEnergy"), 6);
      drawNiceYAxis(ctx, pad, plotW, plotH, rEdges[0], rEdges[rEdges.length - 1], t("neutAxisRatio"), 5);
      ctx.font = "11px monospace";
      ctx.fillStyle = "#38bdf8";
      ctx.fillText(`■ ${t("neutLgNeutron")}`, pad.left + 8, pad.top + 14);
      ctx.fillStyle = "#f59e0b";
      ctx.fillText(`■ ${t("neutLgGamma")}`, pad.left + 150, pad.top + 14);
      drawWatermark(ctx, w, h);
    }
    const cSide = $("canvasNeutSide");
    if (cSide && hObj?.width && hObj?.height) {
      const { ctx, w, h } = prepCanvas(cSide);
      const pad = { left: 56, right: 18, top: 20, bottom: 32 };
      const plotW = Math.max(20, w - pad.left - pad.right);
      const plotH = Math.max(20, h - pad.top - pad.bottom);
      const nx = hObj.width, ny = hObj.height;
      const nProj = new Array(ny).fill(0);
      const gProj = new Array(ny).fill(0);
      for (let j = 0; j < ny; j++) {
        for (let i = 0; i < nx; i++) {
          nProj[j] += hObj.neutron[j * nx + i] || 0;
          gProj[j] += hObj.gamma[j * nx + i] || 0;
        }
      }
      const yMax = Math.max(1, ...nProj, ...gProj) * 1.15;
      const rEdges = hObj.ratio_edges || [0, 1];
      drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, t("neutAxisCounts"), 5);
      drawNiceXAxis(ctx, pad, plotW, plotH, rEdges[0], rEdges[rEdges.length - 1], t("neutAxisRatio"), 5);
      const bw = plotW / ny;
      ctx.fillStyle = "rgba(56, 189, 248, 0.55)";
      for (let j = 0; j < ny; j++) {
        const bh = (nProj[j] / yMax) * plotH;
        ctx.fillRect(pad.left + j * bw + 0.5, pad.top + plotH - bh, Math.max(1.5, bw - 1), bh);
      }
      ctx.fillStyle = "rgba(245, 158, 11, 0.55)";
      for (let j = 0; j < ny; j++) {
        const bh = (gProj[j] / yMax) * plotH;
        ctx.fillRect(pad.left + j * bw + 0.5, pad.top + plotH - bh, Math.max(1.5, bw - 1), bh);
      }
      ctx.font = "11px monospace";
      ctx.fillStyle = "#38bdf8";
      ctx.fillText(`■ ${t("neutLgNeutron")}`, pad.left + 8, pad.top + 14);
      ctx.fillStyle = "#f59e0b";
      ctx.fillText(`■ ${t("neutLgGamma")}`, pad.left + 150, pad.top + 14);
      drawWatermark(ctx, w, h);
    }
    return;
  }

  if (d.mode === "fom") {
    const nVals = parseNeutronNumbers($("txtNeutFomN")?.value);
    const gVals = parseNeutronNumbers($("txtNeutFomG")?.value);
    const all = nVals.concat(gVals);
    const cMain = $("canvasNeutMain");
    if (cMain && all.length) {
      const { ctx, w, h } = prepCanvas(cMain);
      const pad = { left: 56, right: 18, top: 20, bottom: 32 };
      const plotW = Math.max(20, w - pad.left - pad.right);
      const plotH = Math.max(20, h - pad.top - pad.bottom);
      const lo = Math.min(...all), hi = Math.max(...all);
      const span = Math.max(1e-6, hi - lo);
      const nb = 24;
      const nBin = new Array(nb).fill(0), gBin = new Array(nb).fill(0);
      nVals.forEach((v) => { nBin[Math.min(nb - 1, Math.floor(((v - lo) / span) * nb))] += 1; });
      gVals.forEach((v) => { gBin[Math.min(nb - 1, Math.floor(((v - lo) / span) * nb))] += 1; });
      const yMax = Math.max(1, ...nBin, ...gBin) * 1.15;
      drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, t("neutAxisCounts"), 5);
      drawNiceXAxis(ctx, pad, plotW, plotH, lo, hi, t("neutAxisRatio"), 6);
      const bw = plotW / nb;
      ctx.fillStyle = "rgba(56, 189, 248, 0.58)";
      nBin.forEach((c, i) => {
        const bh = (c / yMax) * plotH;
        ctx.fillRect(pad.left + i * bw + 0.5, pad.top + plotH - bh, Math.max(2, bw - 1), bh);
      });
      ctx.fillStyle = "rgba(245, 158, 11, 0.58)";
      gBin.forEach((c, i) => {
        const bh = (c / yMax) * plotH;
        ctx.fillRect(pad.left + i * bw + 0.5, pad.top + plotH - bh, Math.max(2, bw - 1), bh);
      });
      drawWatermark(ctx, w, h);
    } else {
      drawNeutronEmpty("canvasNeutMain");
    }
    const cSide = $("canvasNeutSide");
    if (cSide) {
      const { ctx, w, h } = prepCanvas(cSide);
      const pad = { left: 56, right: 18, top: 20, bottom: 32 };
      const plotW = Math.max(20, w - pad.left - pad.right);
      const plotH = Math.max(20, h - pad.top - pad.bottom);
      const nc = d.neutron || { mean: 0, std: 0 };
      const gc = d.gamma || { mean: 0, std: 0 };
      const lo = Math.min(nc.mean - 3 * Math.max(nc.std, 0.01), gc.mean - 3 * Math.max(gc.std, 0.01));
      const hi = Math.max(nc.mean + 3 * Math.max(nc.std, 0.01), gc.mean + 3 * Math.max(gc.std, 0.01));
      const span = Math.max(1e-6, hi - lo);
      const pts = 120;
      const gauss = (x, mu, sd) => (sd > 0 ? Math.exp(-0.5 * Math.pow((x - mu) / sd, 2)) : 0);
      drawNiceYAxis(ctx, pad, plotW, plotH, 0, 1.1, "norm", 4);
      drawNiceXAxis(ctx, pad, plotW, plotH, lo, hi, t("neutAxisRatio"), 6);
      const drawCurve = (mu, sd, col) => {
        if (!(sd > 0)) return;
        ctx.strokeStyle = col; ctx.lineWidth = 2.2; ctx.beginPath();
        for (let i = 0; i <= pts; i++) {
          const xv = lo + (span * i) / pts;
          const yv = gauss(xv, mu, sd);
          const x = pad.left + (i / pts) * plotW;
          const y = pad.top + plotH - (yv / 1.1) * plotH;
          if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
        }
        ctx.stroke();
      };
      drawCurve(nc.mean, nc.std, "#38bdf8");
      drawCurve(gc.mean, gc.std, "#f59e0b");
      ctx.font = "11px monospace";
      ctx.fillStyle = "#34d399";
      ctx.fillText(`FoM = ${d.fom != null ? Number(d.fom).toFixed(3) : "—"}`, pad.left + 8, pad.top + 14);
      drawWatermark(ctx, w, h);
    }
    return;
  }

  // moderator_scan
  const rows = d.rows || [];
  if (!rows.length) {
    drawNeutronEmpty("canvasNeutMain");
    drawNeutronEmpty("canvasNeutSide");
    return;
  }
  const ds = rows.map((r) => r.d_cm);
  const dMin = ds[0], dMax = Math.max(dMin + 1e-6, ds[ds.length - 1]);
  const cMain = $("canvasNeutMain");
  if (cMain) {
    const { ctx, w, h } = prepCanvas(cMain);
    const pad = { left: 56, right: 54, top: 20, bottom: 32 };
    const plotW = Math.max(20, w - pad.left - pad.right);
    const plotH = Math.max(20, h - pad.top - pad.bottom);
    const flux = rows.map((r) => r.thermal_flux);
    const ages = rows.map((r) => r.fermi_age_cm2);
    const fMin = Math.min(...flux) * 0.98, fMax = Math.max(1e-6, ...flux) * 1.02;
    const aMax = Math.max(1e-6, ...ages) * 1.1;
    drawNiceYAxis(ctx, pad, plotW, plotH, fMin, fMax, t("neutAxisFlux"), 5, "#38bdf8");
    drawNiceXAxis(ctx, pad, plotW, plotH, dMin, dMax, t("neutAxisDepth"), 6);
    const mx = (v) => pad.left + ((v - dMin) / (dMax - dMin)) * plotW;
    const mf = (v) => pad.top + plotH - ((v - fMin) / Math.max(1e-9, fMax - fMin)) * plotH;
    const ma = (v) => pad.top + plotH - (v / aMax) * plotH;
    ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 2.2; ctx.beginPath();
    rows.forEach((r, i) => { if (i === 0) ctx.moveTo(mx(r.d_cm), mf(r.thermal_flux)); else ctx.lineTo(mx(r.d_cm), mf(r.thermal_flux)); });
    ctx.stroke();
    ctx.save(); ctx.strokeStyle = "#f59e0b"; ctx.lineWidth = 1.8; ctx.setLineDash([5, 3]); ctx.beginPath();
    rows.forEach((r, i) => { if (i === 0) ctx.moveTo(mx(r.d_cm), ma(r.fermi_age_cm2)); else ctx.lineTo(mx(r.d_cm), ma(r.fermi_age_cm2)); });
    ctx.stroke(); ctx.restore();
    ctx.font = "10px monospace"; ctx.fillStyle = "#f59e0b";
    for (let i = 0; i <= 4; i++) {
      ctx.fillText(((aMax * (4 - i)) / 4).toFixed(1), pad.left + plotW + 6, pad.top + (plotH * i) / 4 + 3);
    }
    ctx.font = "11px monospace";
    ctx.fillStyle = "#38bdf8"; ctx.fillText(`— ${t("neutLgFlux")}`, pad.left + 8, pad.top + 14);
    ctx.fillStyle = "#f59e0b"; ctx.fillText(`-- ${t("neutLgAge")}`, pad.left + 150, pad.top + 14);
    drawWatermark(ctx, w, h);
  }
  const cSide = $("canvasNeutSide");
  if (cSide) {
    const { ctx, w, h } = prepCanvas(cSide);
    const pad = { left: 56, right: 18, top: 20, bottom: 32 };
    const plotW = Math.max(20, w - pad.left - pad.right);
    const plotH = Math.max(20, h - pad.top - pad.bottom);
    const mc = rows.map((r) => r.mc_mean_energy_mev);
    const ana = rows.map((r) => r.analytic_mean_energy_mev);
    const yLo = Math.min(0, ...mc, ...ana);
    const yHi = Math.max(1e-6, ...mc, ...ana) * 1.1;
    drawNiceYAxis(ctx, pad, plotW, plotH, yLo, yHi, t("neutAxisMeanE"), 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, dMin, dMax, t("neutAxisDepth"), 6);
    const mx = (v) => pad.left + ((v - dMin) / (dMax - dMin)) * plotW;
    const my = (v) => pad.top + plotH - ((v - yLo) / Math.max(1e-9, yHi - yLo)) * plotH;
    ctx.strokeStyle = "#10b981"; ctx.lineWidth = 2.0; ctx.setLineDash([5, 3]); ctx.beginPath();
    rows.forEach((r, i) => { if (i === 0) ctx.moveTo(mx(r.d_cm), my(r.analytic_mean_energy_mev)); else ctx.lineTo(mx(r.d_cm), my(r.analytic_mean_energy_mev)); });
    ctx.stroke(); ctx.setLineDash([]);
    ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 2.2; ctx.beginPath();
    rows.forEach((r, i) => { if (i === 0) ctx.moveTo(mx(r.d_cm), my(r.mc_mean_energy_mev)); else ctx.lineTo(mx(r.d_cm), my(r.mc_mean_energy_mev)); });
    ctx.stroke();
    ctx.font = "11px monospace";
    ctx.fillStyle = "#38bdf8"; ctx.fillText(`— ${t("neutLgMc")}`, pad.left + 8, pad.top + 14);
    ctx.fillStyle = "#10b981"; ctx.fillText(`-- ${t("neutLgAnalytic")}`, pad.left + 145, pad.top + 14);
    drawWatermark(ctx, w, h);
  }
}

function exportNeutronCsv() {
  if (!lastNeutron) return;
  const d = lastNeutron;
  if (d.mode === "psd_density" && d.histogram) {
    const h = d.histogram;
    const lines = ["e_low_mev,e_high_mev,ratio_low,ratio_high,neutron_counts,gamma_counts"];
    for (let j = 0; j < h.height; j++) {
      for (let i = 0; i < h.width; i++) {
        const idx = j * h.width + i;
        const nc = h.neutron[idx] || 0, gc = h.gamma[idx] || 0;
        if (nc || gc) {
          lines.push(`${h.e_edges[i]},${h.e_edges[i + 1]},${h.ratio_edges[j]},${h.ratio_edges[j + 1]},${nc},${gc}`);
        }
      }
    }
    downloadBlob("detforge_neutron_psd_2d.csv", lines.join("\n") + "\n", "text/csv;charset=utf-8");
  } else if (d.mode === "moderator_scan" && d.rows) {
    const lines = ["d_cm,sigma_tr,thermal_flux,diffusion_length_cm,fermi_age_cm2,mc_mean_energy_mev,analytic_mean_energy_mev,mc_rel_err"];
    d.rows.forEach((r) => lines.push([r.d_cm, r.sigma_tr, r.thermal_flux, r.diffusion_length_cm, r.fermi_age_cm2, r.mc_mean_energy_mev, r.analytic_mean_energy_mev, r.mc_rel_err].join(",")));
    downloadBlob("detforge_neutron_moderator_scan.csv", lines.join("\n") + "\n", "text/csv;charset=utf-8");
  } else if (d.mode === "fom") {
    const lines = [
      "class,count,mean,std,fwhm,fom",
      `neutron,${d.neutron.count},${d.neutron.mean},${d.neutron.std},${d.neutron.fwhm},${d.fom ?? ""}`,
      `gamma,${d.gamma.count},${d.gamma.mean},${d.gamma.std},${d.gamma.fwhm},${d.fom ?? ""}`,
    ];
    downloadBlob("detforge_neutron_fom.csv", lines.join("\n") + "\n", "text/csv;charset=utf-8");
  }
}

let lastNeutronWaveformCsv = null;
let lastNeutronWaveformName = "";

async function runNeutronWaveformCsv(csvText, filename) {
  const statusEl = $("neutStatus");
  if (statusEl) statusEl.textContent = t("neutMsgRunning");
  lastNeutronWaveformCsv = csvText;
  lastNeutronWaveformName = filename || "waveforms.csv";
  const isLatest = claimRun("neutron");
  try {
    const num = (id, fb) => {
      const v = Number($(id)?.value);
      return Number.isFinite(v) ? v : fb;
    };
    const splitRaw = ($("numNeutSplit")?.value ?? "").trim();
    const splitVal = splitRaw === "" ? null : Number(splitRaw);
    const req = {
      mode: "waveform_csv",
      waveform_csv: csvText,
      baseline_samples: Math.max(0, Math.min(256, Math.round(num("numNeutBase", 8)))),
      short_gate: Math.max(1, Math.min(4096, Math.round(num("numNeutShortGate", 16)))),
      e_bins: Math.round(num("numNeutEBins", 48)),
      ratio_bins: Math.round(num("numNeutRBins", 48)),
      seed: Math.max(0, Math.round(num("numNeutSeed", 42))),
    };
    if (splitVal !== null && Number.isFinite(splitVal)) req.split_ratio = splitVal;
    const res = await fetch("/api/neutron", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastNeutron = data;
    if ($("selNeutMode")) $("selNeutMode").value = "psd_density";
    syncNeutronMode();
    renderNeutronSummary();
    drawNeutronPlots();
    if (statusEl) {
      const fomStr = data.fom != null ? Number(data.fom).toFixed(3) : "—";
      statusEl.textContent = `${t("neutMsgCsvDone")} (${filename}) · ${data.uploaded_pulses ?? 0} pulses · FoM = ${fomStr}`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabNeutron") })}: ${err.message}`;
  }
}

async function runNeutronStudy() {
  const statusEl = $("neutStatus");
  if (statusEl) statusEl.textContent = t("neutMsgRunning");
  const isLatest = claimRun("neutron");
  try {
    const req = neutronRequestFromUi();
    const res = await fetch("/api/neutron", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastNeutron = data;
    syncNeutronMode();
    renderNeutronSummary();
    drawNeutronPlots();
    if (statusEl) {
      const detail = data.mode === "moderator_scan"
        ? `${data.material} · ${(data.rows || []).length} pts`
        : `FoM = ${data.fom != null ? Number(data.fom).toFixed(3) : "—"}`;
      statusEl.textContent = `${t("neutMsgDone")} · ${detail}`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabNeutron") })}: ${err.message}`;
  }
}

// === Advanced Spectroscopy & ANSI N42.42: POST /api/spectro (df-spectro) ===
let lastSpectro = null;
let spectroLogScale = false;
let spectroSelectedPeak = -1;
const spectroCustomLabels = new Map();
let spectroLastPlotGeom = null;

const SPECTRO_PRESETS = {
  cs137_co60: { isotopes: ["Cs-137", "Co-60"], label: "DetForge Cs-137 + Co-60" },
  cs137: { isotopes: ["Cs-137"], label: "DetForge Cs-137" },
  co60: { isotopes: ["Co-60"], label: "DetForge Co-60" },
  eu152: { isotopes: ["Eu-152"], label: "DetForge Eu-152" },
  ba133: { isotopes: ["Ba-133"], label: "DetForge Ba-133" },
  am241: { isotopes: ["Am-241"], label: "DetForge Am-241" },
  norm: { isotopes: ["K-40", "Th-232", "Ra-226"], label: "DetForge NORM" },
  bg_only: { isotopes: [], label: "DetForge Background Only" },
};

function updateSpectroScaleButton() {
  const btn = $("btnSpectroScale");
  if (btn) btn.textContent = t(spectroLogScale ? "specAdvScaleLog" : "specAdvScaleLin");
}

function spectroPeakLabel(peak, idx) {
  if (spectroCustomLabels.has(idx)) return spectroCustomLabels.get(idx);
  if (peak && peak.matched_isotope) {
    return `${peak.matched_isotope} (${Number(peak.energy_kev).toFixed(1)} keV)`;
  }
  return "";
}

function spectroRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  const presetKey = $("selSpectroPreset")?.value || "cs137_co60";
  const preset = SPECTRO_PRESETS[presetKey] || SPECTRO_PRESETS.cs137_co60;
  return {
    mode: "analyze",
    isotopes: preset.isotopes,
    source_label: preset.label,
    n_channels: 2048,
    kev_per_channel: Math.max(0.1, Math.min(10, num("numSpectroKevCh", 0.73))),
    total_peak_counts: Math.max(0, num("numSpectroPeakCounts", 80000)),
    background_counts: Math.max(0, num("numSpectroBgCounts", 8000)),
    compton_counts: Math.max(0, Math.min(100000, num("numSpectroCompton", 15000))),
    seed: Math.max(0, Math.round(num("numSpectroSeed", 42))),
    energy_tol_kev: Math.max(1, Math.min(100, num("numSpectroTol", 12))),
    efficiency: Math.max(1e-4, Math.min(1, num("numSpectroEff", 0.05))),
    live_time_s: Math.max(1, num("numSpectroLive", 300)),
    detector_area_cm2: Math.max(0.1, num("numSpectroArea", 45)),
    fit_hypermet: Boolean($("chkSpectroHypermet")?.checked),
    auto_calibrate: Boolean($("chkSpectroAutoCal")?.checked),
  };
}

function formatSpectroSci(val, unit = "") {
  if (!Number.isFinite(val) || val === 0) return `0${unit ? " " + unit : ""}`;
  const a = Math.abs(val);
  const s = (a >= 1e4 || a < 1e-2) ? val.toExponential(2) : val.toFixed(a < 10 ? 2 : 1);
  return unit ? `${s} ${unit}` : s;
}

function renderSpectroSummary() {
  const mEl = $("spectroMetrics");
  const bEl = $("spectroAlarmBanner");
  if (!mEl) return;
  if (!lastSpectro) {
    mEl.innerHTML = "";
    if (bEl) bEl.classList.add("hidden");
    return;
  }
  const d = lastSpectro;
  const idents = Array.isArray(d.identifications) ? d.identifications : [];
  const top = idents[0] || null;
  const topPct = top ? (Number(top.posterior || 0) * 100).toFixed(1) : "0.0";
  const thrVal = Number(d.false_alarm_threshold ?? 0.5);
  const thrPct = (thrVal * 100).toFixed(0);
  const second = idents[1];
  const isMixtureOk = Boolean(d.false_alarm)
    && idents.length >= 2
    && Number(idents[0]?.matched_lines || 0) > 0
    && Number(idents[1]?.matched_lines || 0) > 0
    && (Number(idents[0]?.posterior || 0) + Number(idents[1]?.posterior || 0)) >= thrVal;
  const effFalseAlarm = Boolean(d.false_alarm) && !isMixtureOk;
  const peaks = Array.isArray(d.peaks) ? d.peaks : [];
  const mdaRows = Array.isArray(d.currie_mda) ? d.currie_mda : [];
  const topMdaRow = top ? mdaRows.find((r) => r.isotope === top.name) : mdaRows[0];
  const primaryMda = topMdaRow ? Number(topMdaRow.mda_bq) : (d.imported_mda_bq ?? null);
  const h10u = d.ambient_dose?.total_h10_usvh ?? (d.imported_h10_svh != null ? d.imported_h10_svh * 1e6 : 0);

  if (bEl) {
    bEl.classList.remove("hidden");
    if (d._imported) {
      bEl.style.borderColor = "var(--info-border)";
      bEl.style.color = "var(--info-link)";
      bEl.textContent = tf("specAdvAlarmImport", { source: d.source || "N42.42", n: idents.length });
    } else if (isMixtureOk) {
      bEl.style.borderColor = "var(--ok-border)";
      bEl.style.color = "var(--ok-accent)";
      const sumPct = ((Number(idents[0].posterior || 0) + Number(idents[1].posterior || 0)) * 100).toFixed(1);
      const pair = `${idents[0].name} (${(Number(idents[0].posterior || 0) * 100).toFixed(1)}%) + ${idents[1].name} (${(Number(idents[1].posterior || 0) * 100).toFixed(1)}%)`;
      bEl.textContent = tf("specAdvAlarmMix", { pair, sum: sumPct, thr: thrPct });
    } else if (effFalseAlarm) {
      bEl.style.borderColor = "var(--warn-border)";
      bEl.style.color = "var(--warn-accent)";
      bEl.textContent = tf("specAdvAlarmWarn", { pct: topPct, thr: thrPct });
    } else {
      bEl.style.borderColor = "var(--ok-border)";
      bEl.style.color = "var(--ok-accent)";
      bEl.textContent = tf("specAdvAlarmOk", { iso: top ? top.name : "—", pct: topPct, thr: thrPct });
    }
  }

  const alarmText = isMixtureOk
    ? t("specAdvStatusMixture")
    : (effFalseAlarm ? t("specAdvStatusFalseAlarm") : t("specAdvStatusConfident"));
  const alarmColor = effFalseAlarm ? "var(--warn-accent)" : "var(--ok-accent)";
  const subIso = second && second.posterior >= 0.05
    ? `${second.name}: ${(second.posterior * 100).toFixed(1)}%`
    : (top ? `${top.matched_lines ?? 0}/${top.total_lines ?? top.matched_lines ?? 0} γ` : "—");
  const fitCnt = peaks.filter((p) => p.fit_converged).length;

  mEl.innerHTML = `
    <div class="metric-card"><span>${t("specAdvMetricTopIso")}</span><strong>${escapeHtml(top ? top.name : "—")} (${topPct}%)</strong><small>${escapeHtml(subIso)}</small></div>
    <div class="metric-card"><span>${t("specAdvMetricPeaks")}</span><strong>${peaks.length}</strong><small>${t("specAdvFitYes")}: ${fitCnt} · ${Number(d.total_counts || 0).toFixed(0)} cts</small></div>
    <div class="metric-card"><span>${t("specAdvMetricAlarm")}</span><strong style="color:${alarmColor};">${escapeHtml(alarmText)}</strong><small>${t("specAdvConfThreshold")}</small></div>
    <div class="metric-card"><span>${t("specAdvMetricDose")}</span><strong>${formatSpectroSci(h10u, "µSv/h")}</strong><small>${formatSpectroSci(h10u * 1e-6, "Sv/h")}</small></div>
    <div class="metric-card"><span>${t("specAdvMetricMda")}</span><strong>${primaryMda != null ? formatSpectroSci(primaryMda, "Bq") : "—"}</strong><small>${topMdaRow ? `${escapeHtml(topMdaRow.isotope)} @ ${Number(topMdaRow.line_energy_kev).toFixed(1)} keV` : "Currie 95%"}</small></div>
  `;
}

function updateSpectroSelectedInfo() {
  const infoEl = $("spectroSelectedPeakInfo");
  const peaks = lastSpectro?.peaks || [];
  if (!infoEl) return;
  if (spectroSelectedPeak < 0 || spectroSelectedPeak >= peaks.length) {
    infoEl.textContent = t("specAdvPeakNone");
    return;
  }
  const p = peaks[spectroSelectedPeak];
  infoEl.textContent = `#${spectroSelectedPeak + 1} · ${Number(p.energy_kev).toFixed(1)} keV`;
  const isoSel = $("selSpectroPeakIso");
  const lblInp = $("inpSpectroPeakLabel");
  if (isoSel) isoSel.value = p.matched_isotope || "";
  if (lblInp) lblInp.value = spectroPeakLabel(p, spectroSelectedPeak);
}

function selectSpectroPeak(idx) {
  const peaks = lastSpectro?.peaks || [];
  if (idx < 0 || idx >= peaks.length) {
    spectroSelectedPeak = -1;
  } else {
    spectroSelectedPeak = idx;
  }
  updateSpectroSelectedInfo();
  renderSpectroPeaksTable();
  drawSpectroSpectrum();
}

function renderSpectroPeaksTable() {
  const tb = $("spectroPeaksBody");
  if (!tb) return;
  const peaks = lastSpectro?.peaks || [];
  if (!peaks.length) {
    tb.innerHTML = `<tr><td colspan="7" class="muted" style="text-align:center; padding:8px;">${escapeHtml(t("specAdvEmpty"))}</td></tr>`;
    return;
  }
  tb.innerHTML = peaks
    .map((p, idx) => {
      const sel = idx === spectroSelectedPeak;
      const bg = sel ? "background:rgba(56,189,248,0.16);" : "";
      const lbl = spectroPeakLabel(p, idx);
      const isCustom = spectroCustomLabels.has(idx);
      const lblHtml = lbl
        ? `<span style="color:${isCustom ? "var(--warn-accent)" : "var(--ok-accent)"}; font-weight:600;">${escapeHtml(lbl)}</span>`
        : `<span class="muted">${escapeHtml(t("specAdvUnlabeled"))}</span>`;
      const fitTxt = p.fit_converged ? t("specAdvFitYes") : t("specAdvFitNo");
      return `<tr data-peak-idx="${idx}" style="cursor:pointer; ${bg}">
        <td>${idx + 1}</td>
        <td>${Number(p.energy_kev).toFixed(2)}</td>
        <td>${Number(p.area).toFixed(0)}</td>
        <td>${p.fwhm_kev != null && Number(p.fwhm_kev) > 0 ? Number(p.fwhm_kev).toFixed(2) : "—"}</td>
        <td>${escapeHtml(fitTxt)}</td>
        <td>${lblHtml}</td>
        <td>${Number(p.compton_edge_kev || 0).toFixed(1)} / ${Number(p.backscatter_kev || 0).toFixed(1)}</td>
      </tr>`;
    })
    .join("");
  tb.querySelectorAll("tr[data-peak-idx]").forEach((tr) => {
    tr.addEventListener("click", () => selectSpectroPeak(Number(tr.dataset.peakIdx)));
  });
}

function renderSpectroMdaTable() {
  const tb = $("spectroMdaBody");
  if (!tb) return;
  const rows = lastSpectro?.currie_mda || [];
  if (!rows.length) {
    tb.innerHTML = `<tr><td colspan="8" class="muted" style="text-align:center; padding:8px;">${escapeHtml(t("specAdvEmpty"))}</td></tr>`;
    return;
  }
  tb.innerHTML = rows
    .map((r) => {
      const st = r.detected
        ? `<span style="color:var(--ok-accent); font-weight:600;">${escapeHtml(t("specAdvStatusDetected"))}</span>`
        : `<span class="muted">${escapeHtml(t("specAdvStatusBelowLc"))}</span>`;
      return `<tr>
        <td><strong>${escapeHtml(r.isotope)}</strong></td>
        <td>${Number(r.line_energy_kev).toFixed(1)}</td>
        <td>${(Number(r.line_intensity) * 100).toFixed(1)}%</td>
        <td>${Number(r.background_counts).toFixed(1)}</td>
        <td>${Number(r.lc_counts).toFixed(1)}</td>
        <td>${Number(r.ld_counts).toFixed(1)}</td>
        <td>${formatSpectroSci(Number(r.mda_bq))}</td>
        <td>${st}</td>
      </tr>`;
    })
    .join("");
}

function drawSpectroEmpty(canvasId) {
  const c = $(canvasId);
  if (!c) return;
  const { ctx, w, h } = prepCanvas(c);
  const pad = { left: 56, right: 18, top: 18, bottom: 30 };
  drawGrid(ctx, pad, Math.max(20, w - pad.left - pad.right), Math.max(20, h - pad.top - pad.bottom));
  ctx.font = "12px monospace";
  ctx.fillStyle = "#94a3b8";
  ctx.fillText(t("specAdvEmpty"), pad.left + 8, pad.top + 20);
  drawWatermark(ctx, w, h);
}

function spectroPlacePeakLabelY(tx, lw, baseY, placedLabels, minY, maxY, labelH = 13) {
  const stepY = labelH + 2;
  const clampedBase = Math.min(maxY, Math.max(minY, baseY));
  const overlaps = (y) => {
    const top = y - 10;
    const bot = top + labelH;
    return placedLabels.some((b) => {
      const bTop = b.y - 10;
      const bBot = bTop + (b.h ?? labelH);
      return tx < b.x + b.w + 3 && tx + lw + 3 > b.x && top < bBot + 1 && bot + 1 > bTop;
    });
  };
  if (!overlaps(clampedBase)) return clampedBase;
  const maxSteps = Math.max(1, Math.ceil((maxY - minY) / stepY) + 1);
  for (let k = 1; k <= maxSteps; k++) {
    const up = clampedBase - k * stepY;
    if (up >= minY && !overlaps(up)) return up;
    const dn = clampedBase + k * stepY;
    if (dn <= maxY && !overlaps(dn)) return dn;
  }
  return clampedBase;
}

function drawSpectroSpectrum() {
  const c = $("canvasSpectroSpec");
  if (!c) return;
  const d = lastSpectro;
  if (!d || !Array.isArray(d.energies_kev) || !d.energies_kev.length) {
    spectroLastPlotGeom = null;
    drawSpectroEmpty("canvasSpectroSpec");
    return;
  }
  const { ctx, w, h } = prepCanvas(c);
  const pad = { left: 58, right: 18, top: 22, bottom: 32 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);
  const xs = d.energies_kev;
  const ys = d.counts || [];
  const sm = d.smoothed || [];
  const xMin = xs[0];
  const xMax = xs[xs.length - 1] || 1500;
  const xSpan = Math.max(1e-6, xMax - xMin);
  const yVal = (v) => (spectroLogScale ? Math.log10(Math.max(0, v) + 1) : Math.max(0, v));
  let yMax = 1;
  for (let i = 0; i < ys.length; i++) {
    const v = yVal(ys[i]);
    if (v > yMax) yMax = v;
  }
  yMax *= 1.15;
  const mapX = (e) => pad.left + ((e - xMin) / xSpan) * plotW;
  const mapY = (v) => pad.top + plotH - (Math.min(yMax, Math.max(0, yVal(v))) / yMax) * plotH;
  spectroLastPlotGeom = { pad, plotW, plotH, xMin, xMax, w, h };

  drawGrid(ctx, pad, plotW, plotH);
  drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, t("specAdvAxisEnergy"), 6);
  drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, t(spectroLogScale ? "specAdvAxisLogCounts" : "specAdvAxisCounts"), 5);

  // Raw spectrum polyline (downsampled to canvas pixel density for crisp speed)
  const step = Math.max(1, Math.floor(xs.length / Math.max(256, Math.round(plotW * 2))));
  ctx.strokeStyle = "rgba(56, 189, 248, 0.75)";
  ctx.lineWidth = 1.1;
  ctx.beginPath();
  for (let i = 0; i < xs.length; i += step) {
    const px = mapX(xs[i]);
    const py = mapY(ys[i] || 0);
    if (i === 0) ctx.moveTo(px, py);
    else ctx.lineTo(px, py);
  }
  ctx.stroke();

  // SG smoothed overlay
  if (sm.length === xs.length) {
    ctx.strokeStyle = "#f59e0b";
    ctx.lineWidth = 1.4;
    ctx.beginPath();
    for (let i = 0; i < xs.length; i += step) {
      const px = mapX(xs[i]);
      const py = mapY(sm[i] || 0);
      if (i === 0) ctx.moveTo(px, py);
      else ctx.lineTo(px, py);
    }
    ctx.stroke();
  }

  // Compton edge & backscatter markers for selected peak
  const peaks = Array.isArray(d.peaks) ? d.peaks : [];
  if (spectroSelectedPeak >= 0 && spectroSelectedPeak < peaks.length) {
    const sp = peaks[spectroSelectedPeak];
    ctx.save();
    ctx.setLineDash([4, 4]);
    ctx.strokeStyle = "#f472b6";
    ctx.lineWidth = 1.2;
    ctx.font = "10px monospace";
    ctx.fillStyle = "#f472b6";
    if (sp.compton_edge_kev > xMin && sp.compton_edge_kev < xMax) {
      const cx = mapX(sp.compton_edge_kev);
      ctx.beginPath();
      ctx.moveTo(cx, pad.top);
      ctx.lineTo(cx, pad.top + plotH);
      ctx.stroke();
      ctx.fillText(`CE ${sp.compton_edge_kev.toFixed(0)}`, cx + 3, pad.top + 26);
    }
    if (sp.backscatter_kev > xMin && sp.backscatter_kev < xMax) {
      const bx = mapX(sp.backscatter_kev);
      ctx.beginPath();
      ctx.moveTo(bx, pad.top);
      ctx.lineTo(bx, pad.top + plotH);
      ctx.stroke();
      ctx.fillText(`BS ${sp.backscatter_kev.toFixed(0)}`, bx + 3, pad.top + 38);
    }
    ctx.restore();
  }

  // Peak markers & collision-free interactive labels
  ctx.font = "10px monospace";
  const placedLabels = [];
  const labelH = 13;
  peaks.forEach((p, idx) => {
    const px = mapX(p.energy_kev);
    const py = mapY(p.height || 0);
    const sel = idx === spectroSelectedPeak;
    const isCustom = spectroCustomLabels.has(idx);
    const color = sel ? "#38bdf8" : isCustom ? "#fbbf24" : "#34d399";
    ctx.strokeStyle = color;
    ctx.lineWidth = sel ? 2 : 1;
    ctx.beginPath();
    ctx.moveTo(px, pad.top + plotH);
    ctx.lineTo(px, Math.max(pad.top + 4, py));
    ctx.stroke();
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.arc(px, Math.max(pad.top + 4, py), sel ? 4.5 : 3, 0, Math.PI * 2);
    ctx.fill();
    const lbl = spectroPeakLabel(p, idx) || `${Number(p.energy_kev).toFixed(0)} keV`;
    const lw = ctx.measureText(lbl).width + 6;
    const tx = Math.min(pad.left + plotW - lw - 2, Math.max(pad.left + 2, px - lw * 0.5));
    const ty = spectroPlacePeakLabelY(tx, lw, py - 8, placedLabels, pad.top + 12, pad.top + plotH - 4, labelH);
    placedLabels.push({ x: tx, y: ty, w: lw, h: labelH });
    ctx.fillStyle = "rgba(11, 17, 27, 0.78)";
    ctx.fillRect(tx - 2, ty - 10, lw, labelH);
    ctx.fillStyle = color;
    ctx.fillText(lbl, tx + 1, ty);
  });

  drawWatermark(ctx, w, h);
}

function drawSpectroConfidence() {
  const c = $("canvasSpectroConf");
  if (!c) return;
  const d = lastSpectro;
  const idents = Array.isArray(d?.identifications) ? d.identifications : [];
  if (!d || !idents.length) {
    drawSpectroEmpty("canvasSpectroConf");
    return;
  }
  const { ctx, w, h } = prepCanvas(c);
  const pad = { left: 66, right: 86, top: 20, bottom: 32 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  drawGrid(ctx, pad, plotW, plotH);
  drawNiceXAxis(ctx, pad, plotW, plotH, 0, 100, t("specAdvAxisPosterior"), 5);

  // False-alarm threshold vertical line
  const thr = Math.max(0, Math.min(1, Number(d.false_alarm_threshold ?? 0.5)));
  const thrX = pad.left + thr * plotW;
  ctx.save();
  ctx.setLineDash([5, 4]);
  ctx.strokeStyle = "#f59e0b";
  ctx.lineWidth = 1.4;
  ctx.beginPath();
  ctx.moveTo(thrX, pad.top);
  ctx.lineTo(thrX, pad.top + plotH);
  ctx.stroke();
  ctx.restore();

  const shown = idents.slice(0, 11);
  const rowH = plotH / Math.max(1, shown.length);
  const barH = Math.max(8, Math.min(18, rowH * 0.64));
  ctx.font = "11px monospace";
  shown.forEach((id, i) => {
    const p = Math.max(0, Math.min(1, Number(id.posterior || 0)));
    const yMid = pad.top + (i + 0.5) * rowH;
    const bw = Math.max(1.5, p * plotW);
    const barColor = p >= thr ? "#10b981" : p >= 0.1 ? "#38bdf8" : "#475569";
    ctx.fillStyle = barColor;
    ctx.fillRect(pad.left, yMid - barH / 2, bw, barH);

    // Isotope name on the left
    ctx.fillStyle = p >= thr ? "#e2e8f0" : "#94a3b8";
    ctx.textAlign = "right";
    ctx.fillText(String(id.name), pad.left - 6, yMid + 4);

    // Percentage + matched/missed counts on the right
    ctx.textAlign = "left";
    const pctStr = `${(p * 100).toFixed(1)}% (${id.matched_lines ?? 0}/${id.missed_strong ?? 0})`;
    ctx.fillStyle = p >= thr ? "#34d399" : "#94a3b8";
    ctx.fillText(pctStr, pad.left + plotW + 6, yMid + 4);
  });
  ctx.textAlign = "left";
  drawWatermark(ctx, w, h);
}

function drawSpectroPlots() {
  drawSpectroSpectrum();
  drawSpectroConfidence();
}

function buildSpectroExportDoc() {
  const d = lastSpectro;
  if (!d) return null;
  const peaks = Array.isArray(d.peaks) ? d.peaks : [];
  const idents = Array.isArray(d.identifications) ? d.identifications : [];
  const docIdents = [];
  idents
    .filter((id) => (id.matched_lines || 0) > 0 || (id.posterior || 0) >= 0.01)
    .forEach((id) => {
      const lines = peaks
        .filter((p, idx) => {
          const custom = spectroCustomLabels.get(idx);
          return custom ? custom.startsWith(id.name) : p.matched_isotope === id.name;
        })
        .map((p) => ({
          energy_kev: Number(p.energy_kev),
          area: Number(p.area || 0),
          intensity: Number(p.matched_intensity || 1.0),
        }));
      docIdents.push({
        name: id.name,
        posterior: Number(id.posterior || 0),
        matched_lines: Math.max(lines.length, Number(id.matched_lines || 0)),
        missed_strong: Number(id.missed_strong || 0),
        lines,
      });
    });
  // Include any user-assigned custom peak labels not already in docIdents
  spectroCustomLabels.forEach((lbl, idx) => {
    const p = peaks[idx];
    if (!p || !lbl) return;
    const baseName = lbl.split(/\s+/)[0];
    if (!docIdents.some((x) => x.name === baseName)) {
      docIdents.push({
        name: baseName,
        posterior: 1.0,
        matched_lines: 1,
        missed_strong: 0,
        lines: [{ energy_kev: Number(p.energy_kev), area: Number(p.area || 0), intensity: 1.0 }],
      });
    }
  });
  const mdaRows = Array.isArray(d.currie_mda) ? d.currie_mda : [];
  const topIso = idents[0]?.name;
  const mdaRow = topIso ? mdaRows.find((r) => r.isotope === topIso) : null;
  return {
    source: d.source || "DetForge Studio",
    identifications: docIdents,
    h10_svh: d.ambient_dose?.total_h10_svh > 0 ? d.ambient_dose.total_h10_svh : (d.imported_h10_svh ?? null),
    mda_bq: mdaRow?.mda_bq > 0 ? mdaRow.mda_bq : (d.imported_mda_bq ?? null),
  };
}

async function syncSpectroN42Xml() {
  const doc = buildSpectroExportDoc();
  if (!doc) return;
  try {
    const res = await fetch("/api/spectro", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode: "n42_export", document: doc }),
    });
    const data = await readJson(res);
    if (!res.ok) return;
    if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = data.xml || "";
    const st = $("spectroN42Status");
    if (st) st.textContent = t(data.roundtrip_ok ? "specAdvN42RoundtripOk" : "specAdvN42RoundtripWarn");
  } catch (_) {
    // keep previous XML preview if export request fails
  }
}

function applySpectroPeakLabel() {
  const peaks = lastSpectro?.peaks || [];
  if (spectroSelectedPeak < 0 || spectroSelectedPeak >= peaks.length) {
    if ($("spectroStatus")) $("spectroStatus").textContent = t("specAdvSelectPeakFirst");
    return;
  }
  const iso = $("selSpectroPeakIso")?.value || "";
  const custom = ($("inpSpectroPeakLabel")?.value || "").trim();
  const label = custom || (iso ? `${iso} (${Number(peaks[spectroSelectedPeak].energy_kev).toFixed(1)} keV)` : "");
  if (label) spectroCustomLabels.set(spectroSelectedPeak, label);
  else spectroCustomLabels.delete(spectroSelectedPeak);
  renderSpectroPeaksTable();
  drawSpectroSpectrum();
  syncSpectroN42Xml();
}

function clearSpectroPeakLabels() {
  spectroCustomLabels.clear();
  updateSpectroSelectedInfo();
  renderSpectroPeaksTable();
  drawSpectroSpectrum();
  if (lastSpectro?.n4242_xml && $("txtSpectroN42Xml")) {
    $("txtSpectroN42Xml").value = lastSpectro.n4242_xml;
  }
}

async function importSpectroN42Xml(xmlText) {
  const statusEl = $("spectroStatus");
  const n42El = $("spectroN42Status");
  const xml = String(xmlText ?? $("txtSpectroN42Xml")?.value ?? "").trim();
  if (!xml) {
    if (statusEl) statusEl.textContent = t("specAdvN42EmptyXml");
    return;
  }
  if (statusEl) statusEl.textContent = t("specAdvMsgRunning");
  try {
    const res = await fetch("/api/spectro", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode: "n42_import", xml }),
    });
    const data = await readJson(res);
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    const doc = data.document || {};
    if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = data.canonical_xml || xml;
    if (n42El) n42El.textContent = t(data.roundtrip_ok ? "specAdvN42RoundtripOk" : "specAdvN42RoundtripWarn");

    const importedIdents = (doc.identifications || []).map((id) => ({
      name: id.name,
      posterior: id.posterior,
      matched_lines: id.matched_lines,
      missed_strong: id.missed_strong,
      total_lines: (id.lines || []).length || id.matched_lines,
    }));
    const prevPeaks = Array.isArray(lastSpectro?.peaks) ? lastSpectro.peaks : [];
    const importedPeaks = [];
    (doc.identifications || []).forEach((id) => {
      (id.lines || []).forEach((ln) => {
        const eKev = Number(ln.energy_kev || 0);
        const matchPrev = prevPeaks.find((pp) => Math.abs(Number(pp.energy_kev || 0) - eKev) <= 8.0);
        const compton = eKev > 0 ? eKev / (1 + 510.99895 / (2 * eKev)) : 0;
        const backscatter = eKev > 0 ? eKev - compton : 0;
        importedPeaks.push({
          energy_kev: eKev,
          area: ln.area,
          fwhm_kev: matchPrev && Number(matchPrev.fwhm_kev) > 0 ? matchPrev.fwhm_kev : null,
          fit_converged: true,
          matched_isotope: id.name,
          matched_intensity: ln.intensity,
          compton_edge_kev: matchPrev && Number(matchPrev.compton_edge_kev) > 0 ? matchPrev.compton_edge_kev : compton,
          backscatter_kev: matchPrev && Number(matchPrev.backscatter_kev) > 0 ? matchPrev.backscatter_kev : backscatter,
        });
      });
    });

    lastSpectro = {
      ...(lastSpectro || {}),
      _imported: true,
      source: doc.source || "N42.42",
      identifications: importedIdents,
      false_alarm: !importedIdents.some((x) => Number(x.posterior || 0) >= 0.5),
      false_alarm_threshold: 0.5,
      imported_h10_svh: doc.h10_svh ?? null,
      imported_mda_bq: doc.mda_bq ?? null,
      peaks: importedPeaks.length ? importedPeaks : (lastSpectro?.peaks || []),
      n4242_xml: data.canonical_xml || xml,
    };
    spectroCustomLabels.clear();
    spectroSelectedPeak = lastSpectro.peaks.length ? 0 : -1;
    renderSpectroSummary();
    updateSpectroSelectedInfo();
    renderSpectroPeaksTable();
    renderSpectroMdaTable();
    drawSpectroPlots();
    if (statusEl) statusEl.textContent = `${t("specAdvN42Imported")} · ${doc.source || "N42.42"}`;
  } catch (err) {
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabSpectro") })}: ${err.message}`;
  }
}

async function downloadSpectroN42() {
  const statusEl = $("spectroStatus");
  const doc = buildSpectroExportDoc();
  if (doc) {
    try {
      const res = await fetch("/api/spectro", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mode: "n42_export", document: doc }),
      });
      const data = await readJson(res);
      if (res.ok && data.xml) {
        if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = data.xml;
        downloadBlob("detforge_spectro_n4242.n42", data.xml, "application/xml;charset=utf-8");
        if (statusEl) statusEl.textContent = t("specAdvN42Exported");
        return;
      }
    } catch (_) {
      // fall back to textarea content
    }
  }
  const fallbackXml = ($("txtSpectroN42Xml")?.value || "").trim();
  if (!fallbackXml) {
    if (statusEl) statusEl.textContent = t("specAdvN42EmptyXml");
    return;
  }
  downloadBlob("detforge_spectro_n4242.n42", fallbackXml, "application/xml;charset=utf-8");
  if (statusEl) statusEl.textContent = t("specAdvN42Exported");
}

function exportSpectroCsv() {
  if (!lastSpectro) return;
  const d = lastSpectro;
  const lines = ["channel,energy_kev,counts,smoothed"];
  const xs = d.energies_kev || [];
  const ys = d.counts || [];
  const sm = d.smoothed || [];
  for (let i = 0; i < xs.length; i++) {
    lines.push(`${i},${xs[i]},${ys[i] ?? 0},${sm[i] ?? 0}`);
  }
  downloadBlob("detforge_spectro_spectrum.csv", lines.join("\n") + "\n", "text/csv;charset=utf-8");
}

async function runSpectroStudyFromFile(payload, filename, isBinaryChn = false) {
  const statusEl = $("spectroStatus");
  const n42El = $("spectroN42Status");
  if (statusEl) statusEl.textContent = t("specAdvMsgRunning");
  const isLatest = claimRun("spectro");
  try {
    const req = spectroRequestFromUi();
    delete req.isotopes;
    if (isBinaryChn) req.spectrum_b64 = payload;
    else req.spectrum_text = payload;
    req.source_label = filename || "Uploaded Lab Spectrum";
    const res = await fetch("/api/spectro", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastSpectro = data;
    if ($("numSpectroKevCh") && Number.isFinite(Number(data.kev_per_channel))) {
      $("numSpectroKevCh").value = Number(data.kev_per_channel).toFixed(3);
    }
    spectroCustomLabels.clear();
    spectroSelectedPeak = (data.peaks && data.peaks.length) ? 0 : -1;
    if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = data.n4242_xml || "";
    if (n42El) n42El.textContent = t("specAdvN42RoundtripOk");
    renderSpectroSummary();
    updateSpectroSelectedInfo();
    renderSpectroPeaksTable();
    renderSpectroMdaTable();
    drawSpectroPlots();
    if (statusEl) {
      const top = data.identifications?.[0];
      const topStr = top ? `${top.name} ${(top.posterior * 100).toFixed(1)}%` : "—";
      const ac = data.auto_calibration;
      const calStr = ac ? ` · cal=${Number(ac.kev_per_channel).toFixed(3)} keV/ch R²=${Number(ac.r2).toFixed(4)}` : "";
      statusEl.textContent = `${t("specAdvMsgDone")} (${filename}) · ${topStr} · ${(data.peaks || []).length} pk${calStr}`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabSpectro") })}: ${err.message}`;
  }
}

async function runSpectroStudy() {
  const statusEl = $("spectroStatus");
  const n42El = $("spectroN42Status");
  if (statusEl) statusEl.textContent = t("specAdvMsgRunning");
  const isLatest = claimRun("spectro");
  try {
    const req = spectroRequestFromUi();
    const res = await fetch("/api/spectro", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await readJson(res);
    if (!isLatest()) return;
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastSpectro = data;
    spectroCustomLabels.clear();
    spectroSelectedPeak = (data.peaks && data.peaks.length) ? 0 : -1;
    if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = data.n4242_xml || "";
    if (n42El) n42El.textContent = t("specAdvN42RoundtripOk");
    renderSpectroSummary();
    updateSpectroSelectedInfo();
    renderSpectroPeaksTable();
    renderSpectroMdaTable();
    drawSpectroPlots();
    if (statusEl) {
      const top = data.identifications?.[0];
      const topStr = top ? `${top.name} ${(top.posterior * 100).toFixed(1)}%` : "—";
      statusEl.textContent = `${t("specAdvMsgDone")} · ${topStr} · ${(data.peaks || []).length} pk`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("tabSpectro") })}: ${err.message}`;
  }
}

// === Optimization & UQ (E6): POST /api/opt (df-opt) — Bayesian optimization, MC-UQ (Sobol), Pareto ===
function optuqRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  return {
    mode: $("selOptuqMode").value,
    benchmark: $("selOptuqBench").value,
    seed: Math.round(num("numOptuqSeed", 12345)),
    n_init: Math.round(num("numOptuqNInit", 8)),
    n_iter: Math.round(num("numOptuqNIter", 24)),
    n_samples: Math.round(num("numOptuqNSamples", 4096)),
    sampling: $("selOptuqSampling").value,
    acquisition: $("selOptuqAcq").value,
    rho: num("numOptuqRho", 0),
  };
}

async function pollOptuqJob(jobId) {
  for (;;) {
    const r = await fetch(`/api/job/${jobId}`);
    const job = await readJson(r);
    if (!r.ok) throw new Error(job.error || `Job poll failed (HTTP ${r.status})`);
    if (job.status === "done") return job.result;
    if (job.status === "error") throw new Error(job.error || "Opt job failed");
    if (job.status === "cancelled") return null;
    const p = job.progress;
    $("optuqStatus").textContent = `${t("optuqMsgRunning")} ${p ? `${p.done}/${p.total}` : ""}`;
    await sleep(JOB_POLL_MS);
  }
}

function renderOptuqSummary() {
  const box = $("optuqMetrics");
  if (!box) return;
  if (!lastOptuq) {
    box.innerHTML = `<div class="metric-card"><span>${escapeHtml(t("optuqEmpty"))}</span></div>`;
    return;
  }
  const r = lastOptuq;
  const ms = Number.isFinite(Number(r.elapsed_ms)) ? `${Number(r.elapsed_ms).toFixed(1)} ms` : "—";
  const fmt = (v) => (Number.isFinite(Number(v)) ? Number(v).toPrecision(4) : "—");
  let cards = "";
  if (r.mode === "bayes") {
    cards = `
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiBest"))}</span><strong>${fmt(r.best_f)}</strong><small>${escapeHtml(t("optuqKpiEvals"))}: ${r.n_evaluations} · ${ms}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiLml"))}</span><strong>${fmt(r.gp_log_marginal_likelihood)}</strong></div>`;
  } else if (r.mode === "uq") {
    const s1 = Array.isArray(r.sobol_first) ? r.sobol_first : [];
    const st = Array.isArray(r.sobol_total) ? r.sobol_total : [];
    const ci = Array.isArray(r.ci95) ? r.ci95 : [0, 0];
    const estTag = r.sobol_estimator === "saltelli_jansen"
      ? "Saltelli/Jansen"
      : escapeHtml(String(r.sobol_estimator || "Saltelli/Jansen"));
    const perDim = s1.length
      ? s1.map((v, i) => `x${i + 1}: ${fmt(v)} / ${fmt(st[i])}`).join(" · ")
      : "—";
    const warn = Array.isArray(r.warnings) && r.warnings.length
      ? ` · ⚠ ${escapeHtml(String(r.warnings[0]))}`
      : "";
    cards = `
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiMean"))}</span><strong>${fmt(r.mean)}</strong><small>${escapeHtml(t("optuqKpiStd"))}: ${fmt(r.std)} · N=${r.n}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiSobol"))}</span><strong>${escapeHtml(perDim)}</strong><small>${estTag}${warn}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiCi95"))}</span><strong>[${fmt(ci[0])}, ${fmt(ci[1])}]</strong><small>±${fmt((ci[1] - ci[0]) / 2)}</small></div>`;
  } else {
    cards = `
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiFront"))}</span><strong>${Array.isArray(r.front) ? r.front.length : 0}</strong><small>${escapeHtml(t("optuqKpiDom"))}: ${r.dominated ?? "—"}</small></div>
      <div class="metric-card"><span>${escapeHtml(t("optuqKpiCands"))}</span><strong>${r.n_candidates ?? "—"}</strong><small>${ms}</small></div>`;
  }
  box.innerHTML = cards;
}

function optuqDrawLine(canvas, series, xLabel, yLabel) {
  if (!canvas || !series?.length) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 64, right: 18, top: 24, bottom: 34 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  const n = series.length;
  const yMin = Math.min(...series);
  const yMax = Math.max(...series);
  const ySc = niceScale(yMin, yMax, 5);
  const yLo = ySc.niceMin;
  const yHi = Math.max(yLo + 1e-12, ySc.niceMax);
  drawNiceYAxis(ctx, pad, plotW, plotH, yLo, yHi, yLabel, 5);
  drawNiceXAxis(ctx, pad, plotW, plotH, 1, Math.max(2, n), xLabel, 5);
  ctx.strokeStyle = "#38bdf8";
  ctx.lineWidth = 1.8;
  ctx.beginPath();
  series.forEach((v, i) => {
    const x = pad.left + (n === 1 ? plotW / 2 : (i / (n - 1)) * plotW);
    const y = pad.top + plotH - ((v - yLo) / (yHi - yLo)) * plotH;
    if (i === 0) ctx.moveTo(x, y);
    else ctx.lineTo(x, y);
  });
  ctx.stroke();
  drawWatermark(ctx, w, h);
}

function optuqDrawScatter(canvas, pts, xLabel, yLabel, highlight) {
  if (!canvas || !pts?.length) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 64, right: 18, top: 24, bottom: 34 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  const xs = pts.map((p) => p[0]);
  const ys = pts.map((p) => p[1]);
  const xSc = niceScale(Math.min(...xs), Math.max(...xs), 5);
  const ySc = niceScale(Math.min(...ys), Math.max(...ys), 5);
  const xLo = xSc.niceMin, xHi = Math.max(xLo + 1e-12, xSc.niceMax);
  const yLo = ySc.niceMin, yHi = Math.max(yLo + 1e-12, ySc.niceMax);
  drawNiceYAxis(ctx, pad, plotW, plotH, yLo, yHi, yLabel, 5);
  drawNiceXAxis(ctx, pad, plotW, plotH, xLo, xHi, xLabel, 5);
  ctx.fillStyle = "rgba(56, 189, 248, 0.6)";
  pts.forEach((p) => {
    const x = pad.left + ((p[0] - xLo) / (xHi - xLo)) * plotW;
    const y = pad.top + plotH - ((p[1] - yLo) / (yHi - yLo)) * plotH;
    ctx.beginPath();
    ctx.arc(x, y, 2.4, 0, Math.PI * 2);
    ctx.fill();
  });
  if (highlight?.length) {
    ctx.fillStyle = "#f472b6";
    highlight.forEach((p) => {
      const x = pad.left + ((p[0] - xLo) / (xHi - xLo)) * plotW;
      const y = pad.top + plotH - ((p[1] - yLo) / (yHi - yLo)) * plotH;
      ctx.beginPath();
      ctx.arc(x, y, 3.6, 0, Math.PI * 2);
      ctx.fill();
    });
  }
  drawWatermark(ctx, w, h);
}

function drawOptuqPlots() {
  const r = lastOptuq;
  if (!r) return;
  if (r.mode === "bayes") {
    optuqDrawLine($("canvasOptuqConv"), r.convergence || [], t("optuqAxisEval"), t("optuqAxisValue"));
    const pts = (r.samples || []).map((s) => [Array.isArray(s.x) ? s.x[0] : 0, s.f]);
    optuqDrawScatter($("canvasOptuqDist"), pts, t("optuqAxisX1"), t("optuqAxisValue"), null);
  } else if (r.mode === "uq") {
    const ys = (r.samples || []).map((s) => s.f);
    optuqDrawHist($("canvasOptuqConv"), ys, t("optuqAxisValue"), t("optuqAxisCount"));
    const pts = (r.samples || []).map((s) => [Array.isArray(s.x) ? s.x[0] : 0, s.f]);
    optuqDrawScatter($("canvasOptuqDist"), pts, t("optuqAxisX1"), t("optuqAxisValue"), null);
  } else {
    const front = (r.front || []).map((p) => [p[0], p[1]]);
    const all = (r.candidates || []).map((c) => [c.objectives[0], c.objectives[1]]);
    optuqDrawScatter($("canvasOptuqConv"), all, t("optuqAxisX1"), t("optuqAxisX2"), front);
    const xs = (r.candidates || []).map((c) => c.u[0]);
    optuqDrawHist($("canvasOptuqDist"), xs, t("optuqAxisX1"), t("optuqAxisCount"));
  }
}

function optuqDrawHist(canvas, values, xLabel, yLabel) {
  if (!canvas || !values?.length) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 64, right: 18, top: 24, bottom: 34 };
  const plotW = w - pad.left - pad.right;
  const plotH = h - pad.top - pad.bottom;
  const nb = Math.min(48, Math.max(8, Math.ceil(Math.sqrt(values.length))));
  const vMin = Math.min(...values);
  const vMax = Math.max(...values);
  const span = Math.max(1e-12, vMax - vMin);
  const bins = new Array(nb).fill(0);
  values.forEach((v) => {
    const b = Math.min(nb - 1, Math.floor(((v - vMin) / span) * nb));
    bins[b] += 1;
  });
  const cMax = Math.max(1, ...bins) * 1.12;
  drawNiceYAxis(ctx, pad, plotW, plotH, 0, cMax, yLabel, 4);
  drawNiceXAxis(ctx, pad, plotW, plotH, vMin, vMax, xLabel, 5);
  const bw = plotW / nb;
  ctx.fillStyle = "#38bdf8";
  bins.forEach((c, i) => {
    const bh = (c / cMax) * plotH;
    ctx.fillRect(pad.left + i * bw + 1, pad.top + plotH - bh, Math.max(1, bw - 2), bh);
  });
  drawWatermark(ctx, w, h);
}

async function runOptuq() {
  $("optuqStatus").textContent = t("optuqMsgRunning");
  try {
    const res = await fetch("/api/opt", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(optuqRequestFromUi()),
    });
    let data = await readJson(res);
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    if (res.status === 202 && data.job_id != null) data = await pollOptuqJob(data.job_id);
    if (!data) {
      $("optuqStatus").textContent = t("jobCancelled");
      return;
    }
    lastOptuq = data;
    renderOptuqSummary();
    drawOptuqPlots();
    $("optuqStatus").textContent = `${t("optuqMsgDone")} · ${data.benchmark} · ${Number(data.elapsed_ms).toFixed(1)} ms`;
  } catch (err) {
    $("optuqStatus").textContent = `${tf("errOf", { what: t("lblOptuq") })}: ${err.message}`;
  }
}

// === DAQ / DSP / TDC: POST /api/daq (df-daq engine) ===
function daqRequestFromUi() {
  const num = (id, fb) => {
    const v = Number($(id)?.value);
    return Number.isFinite(v) ? v : fb;
  };
  const sourceMode = $("selDaqSource")?.value || "synthetic_tia";
  const req = {
    source_mode: sourceMode,
    f_s_mhz: num("numDaqFsMhz", 100),
    n_bits: Math.round(num("selDaqBits", 12)),
    fsr_v: num("numDaqFsrV", 2.0),
    thermal_noise_rms_mv: num("numDaqNoiseMv", 0.8),
    aperture_jitter_ps: num("numDaqJitterPs", 5.0),
    filter_kind: $("selDaqFilter")?.value || "trapezoid",
    trap_rise: Math.max(1, Math.round(num("numDaqTrapRise", 6))),
    trap_flat_top: Math.max(0, Math.round(num("numDaqTrapFlat", 4))),
    trap_fall: Math.max(1, Math.round(num("numDaqTrapRise", 6))),
    trigger_kind: $("selDaqTrigKind")?.value || "dcfd",
    threshold_mv: Math.max(0, num("numDaqThreshMv", 60)),
    blr_enabled: Boolean($("chkDaqBlr")?.checked),
    tdc_bin_width_ps: num("numDaqTdcPs", 50),
    n_channels: 4,
    m_of_n: Math.min(4, Math.max(1, Math.round(num("numDaqMofN", 3)))),
    coinc_window_ns: Math.max(0.5, num("numDaqCoincWinNs", 20)),
    veto_enabled: Boolean($("chkDaqVeto")?.checked),
  };
  if (sourceMode === "analog_trace") {
    const wf = lastRun?.report?.sample_waveform;
    const fieldV = lastField?.spice?.voltage_mv || lastField?.spice?.v_mv;
    if (wf?.t_ns?.length >= 4 && wf?.voltage_mv?.length === wf.t_ns.length) {
      req.analog_t_ns = wf.t_ns;
      req.analog_v_mv = wf.voltage_mv;
    } else if (lastField?.spice?.t_ns?.length >= 4 && fieldV?.length === lastField.spice.t_ns.length) {
      req.analog_t_ns = lastField.spice.t_ns;
      req.analog_v_mv = fieldV;
    }
  }
  return req;
}

function renderDaqSummary() {
  if (!lastDaq || !$("daqMetrics")) return;
  const d = lastDaq;
  const fixedTag = d.dsp.fixed_point_max_diff_mv != null
    ? ` · Q24 Δ=${d.dsp.fixed_point_max_diff_mv.toFixed(4)} mV`
    : "";
  $("daqMetrics").innerHTML = `
    <div class="metric-card"><span>${t("daqMetricAdc")}</span><strong>${d.adc.analytic_fs_enob.toFixed(2)} bit · ${d.adc.analytic_fs_snr_db.toFixed(1)} dB</strong><small>${d.effective_f_s_mhz.toFixed(0)} MSPS · ${d.adc.n_bits}b · LSB ${d.adc.lsb_mv.toFixed(3)} mV · clip ${(d.adc.clipped_fraction * 100).toFixed(2)}%</small></div>
    <div class="metric-card"><span>${t("daqMetricDsp")}</span><strong>${d.dsp.n_triggers_accepted} / ${d.dsp.n_triggers_raw}</strong><small>${d.dsp.filter_kind} · ${d.dsp.trigger_kind} · ${d.dsp.n_pur_rejected > 0 ? `PUR -${d.dsp.n_pur_rejected}` : "PUR 0"}${fixedTag}</small></div>
    <div class="metric-card"><span>${t("daqMetricEnergy")}</span><strong>${d.energy_hist.mean_mv.toFixed(1)} mV</strong><small>FWHM ${d.energy_hist.fwhm_pct.toFixed(2)}% · σ_noise ${d.dsp.filtered_noise_rms_mv.toFixed(2)} mV</small></div>
    <div class="metric-card"><span>${t("daqMetricTdc")}</span><strong>σ_t = ${d.tdc.total_timing_rms_ps.toFixed(1)} ps</strong><small>LSB ${d.tdc.bin_width_ps.toFixed(0)} ps · quant ${d.tdc.quant_rms_ps.toFixed(1)} ps · DNL ${d.tdc.dnl_rms_lsb.toFixed(2)}</small></div>
    <div class="metric-card"><span>${t("daqMetricCoinc")}</span><strong>${d.coinc.n_accepted} acc</strong><small>${d.coinc.m_of_n}/${d.coinc.n_channels} · rej M=${d.coinc.n_rejected_m_of_n} · veto=${d.coinc.n_rejected_veto}</small></div>`;
}

function drawDaqPlots() {
  if (!lastDaq) return;
  const d = lastDaq;
  const wf = d.waveforms;

  // 1. Raw vs Digitized vs Filtered waveform overlay + trigger markers
  const cWave = $("canvasDaqWave");
  if (cWave && wf?.t_ns?.length >= 2) {
    const { ctx, w, h } = prepCanvas(cWave);
    const pad = { left: 56, right: 20, top: 18, bottom: 28 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    const ts = wf.t_ns;
    const tMin = ts[0];
    const tMax = Math.max(tMin + 1, ts[ts.length - 1]);
    const allY = [...wf.raw_mv, ...wf.digitized_mv, ...wf.filtered_mv];
    const yLoRaw = Math.min(0, ...allY);
    const yHiRaw = Math.max(10, ...allY);
    const ySc = niceScale(yLoRaw * 1.08, yHiRaw * 1.12, 5);
    const yMin = ySc.niceMin;
    const yMax = Math.max(yMin + 1, ySc.niceMax);
    drawNiceYAxis(ctx, pad, plotW, plotH, yMin, yMax, "mV", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, tMin, tMax, "ns", 6);

    const mx = (tv) => pad.left + ((tv - tMin) / Math.max(1e-9, tMax - tMin)) * plotW;
    const my = (vv) => pad.top + plotH - ((vv - yMin) / Math.max(1e-9, yMax - yMin)) * plotH;

    // Trigger markers
    if (Array.isArray(wf.trigger_times_ns)) {
      ctx.save();
      ctx.strokeStyle = "rgba(244, 114, 182, 0.72)";
      ctx.setLineDash([4, 3]);
      ctx.lineWidth = 1.2;
      for (const trigT of wf.trigger_times_ns) {
        if (trigT < tMin || trigT > tMax) continue;
        const x = mx(trigT);
        ctx.beginPath();
        ctx.moveTo(x, pad.top);
        ctx.lineTo(x, pad.top + plotH);
        ctx.stroke();
      }
      ctx.restore();
    }

    const trace = (arr, color, lw, dash = []) => {
      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = lw;
      ctx.setLineDash(dash);
      ctx.beginPath();
      for (let i = 0; i < ts.length; i++) {
        const x = mx(ts[i]);
        const y = my(arr[i]);
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();
      ctx.restore();
    };
    trace(wf.raw_mv, "#f59e0b", 1.5, [5, 3]);
    trace(wf.digitized_mv, "#38bdf8", 1.5);
    trace(wf.filtered_mv, "#10b981", 2.2);
    drawWatermark(ctx, w, h);
  }

  // 2. Energy histogram
  const cE = $("canvasDaqEnergyHist");
  if (cE && d.energy_hist?.counts?.length) {
    const { ctx, w, h } = prepCanvas(cE);
    const pad = { left: 50, right: 18, top: 18, bottom: 28 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    const cnts = d.energy_hist.counts;
    const xs = d.energy_hist.bin_centers_mv;
    const yMax = Math.max(1, ...cnts) * 1.15;
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, t("daqAxisCounts"), 4);
    drawNiceXAxis(ctx, pad, plotW, plotH, xs[0], xs[xs.length - 1], "mV", 5);
    const bw = plotW / cnts.length;
    ctx.fillStyle = "rgba(16, 185, 129, 0.72)";
    for (let i = 0; i < cnts.length; i++) {
      const bh = (cnts[i] / yMax) * plotH;
      ctx.fillRect(pad.left + i * bw + 1, pad.top + plotH - bh, Math.max(2, bw - 2), bh);
    }
    drawWatermark(ctx, w, h);
  }

  // 3. TDC arrival-time histogram
  const cT = $("canvasDaqTimeHist");
  if (cT && d.time_hist?.counts?.length) {
    const { ctx, w, h } = prepCanvas(cT);
    const pad = { left: 50, right: 18, top: 18, bottom: 28 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    const cnts = d.time_hist.counts;
    const xs = d.time_hist.bin_centers_ns;
    const yMax = Math.max(1, ...cnts) * 1.15;
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, t("daqAxisCounts"), 4);
    drawNiceXAxis(ctx, pad, plotW, plotH, xs[0], xs[xs.length - 1], "ns", 5);
    const bw = plotW / cnts.length;
    ctx.fillStyle = "rgba(56, 189, 248, 0.75)";
    for (let i = 0; i < cnts.length; i++) {
      const bh = (cnts[i] / yMax) * plotH;
      ctx.fillRect(pad.left + i * bw + 1, pad.top + plotH - bh, Math.max(2, bw - 2), bh);
    }
    drawWatermark(ctx, w, h);
  }
}

async function runDaqStudy() {
  const req = daqRequestFromUi();
  const statusEl = $("daqStatus");
  if (statusEl) statusEl.textContent = t("daqMsgRunning");
  const fallbackNote = req.source_mode === "analog_trace" && !req.analog_t_ns
    ? ` · ${t("daqMsgNoStudyWave")}`
    : "";
  const isLatest = claimRun("daq");
  try {
    const res = await fetch("/api/daq", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(req),
    });
    const data = await res.json();
    if (!isLatest()) return;
    if (!res.ok) throw new Error(data.error || data.message || `HTTP ${res.status}`);
    lastDaq = data;
    renderDaqSummary();
    drawDaqPlots();
    if (statusEl) {
      statusEl.textContent = `${t("daqMsgDone")} · ${data.source_used} · ${data.dsp.n_triggers_accepted} trig${fallbackNote}`;
    }
  } catch (err) {
    if (!isLatest()) return;
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("lblDaq") })}: ${err.message}`;
  }
}

function drawCoincPlots() {
  if (!lastCoinc) return;
  const cTof = $("canvasTof");
  if (cTof && lastCoinc.tof_counts?.length) {
    const { ctx, w, h } = prepCanvas(cTof);
    const pad = { left: 48, right: 16, top: 20, bottom: 28 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    drawGrid(ctx, pad, plotW, plotH);

    const n = lastCoinc.tof_counts.length;
    const yMax = Math.max(1, ...lastCoinc.tof_counts, ...(lastCoinc.tof_fit_curve || [0])) * 1.15;
    const barW = plotW / n;
    ctx.fillStyle = "rgba(56, 189, 248, 0.55)";
    for (let i = 0; i < n; i++) {
      const y = mapYVal(lastCoinc.tof_counts[i], yMax, tofLogScale, pad.top, plotH);
      ctx.fillRect(pad.left + i * barW + 0.5, y, Math.max(1, barW - 1), Math.max(0, pad.top + plotH - y));
    }
    if (lastCoinc.tof_fit && lastCoinc.tof_fit_curve.length === n) {
      ctx.strokeStyle = "#f59e0b"; ctx.lineWidth = 2.2; ctx.beginPath();
      for (let i = 0; i < n; i++) {
        const x = pad.left + (i + 0.5) * barW, y = mapYVal(lastCoinc.tof_fit_curve[i], yMax, tofLogScale, pad.top, plotH);
        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      }
      ctx.stroke();
    }
    ctx.fillStyle = "#94a3b8"; ctx.font = "11px monospace";
    for (let i = 0; i <= 4; i++) ctx.fillText(Math.round((yMax * (4 - i)) / 4).toString(), 6, pad.top + (plotH * i) / 4 + 4);
    const xMin = lastCoinc.tof_bin_centers_ns[0], xMax = lastCoinc.tof_bin_centers_ns[n - 1];
    drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, "ns", 6);
    drawWatermark(ctx, w, h);
  }

  const cGeo = $("canvasCoincGeo");
  if (cGeo && lastCoinc.geometry) {
    const g = lastCoinc.geometry;
    const { ctx, w, h } = prepCanvas(cGeo);
    const isPet = isPetMode(lastCoinc.mode);
    const isTomo = lastCoinc.mode === "muon-tomography" && lastCoinc.tomography;
    ctx.fillStyle = "#0b1220";
    ctx.fillRect(0, 0, w, h);

    if (isTomo) {
      drawTomographyGeo(ctx, w, h, lastCoinc.tomography, g);
    } else if (isPet) {
      // Horizontal back-to-back PET pair along Z with off-center positron source and Ω cones
      const cy = h * 0.52;
      const x1 = w * 0.16;
      const x2 = w * 0.84;
      const span = x2 - x1;
      const detH = Math.max(26, Math.min(76, 20 + Math.sqrt(g.det_x_mm) * 6));
      const detW = Math.max(14, Math.min(34, g.det_thick_mm * 0.9));
      const zFrac = Math.max(-0.42, Math.min(0.42, g.source_offset_mm / Math.max(1, g.separation_mm)));
      const sx = 0.5 * (x1 + x2) + zFrac * span;

      // Solid angle cones
      ctx.fillStyle = "rgba(52, 211, 153, 0.14)";
      ctx.beginPath(); ctx.moveTo(sx, cy); ctx.lineTo(x1 + detW, cy - detH / 2); ctx.lineTo(x1 + detW, cy + detH / 2); ctx.closePath(); ctx.fill();
      ctx.beginPath(); ctx.moveTo(sx, cy); ctx.lineTo(x2 - detW, cy - detH / 2); ctx.lineTo(x2 - detW, cy + detH / 2); ctx.closePath(); ctx.fill();

      // LOR axis
      ctx.strokeStyle = "rgba(245, 158, 11, 0.7)"; ctx.setLineDash([5, 4]); ctx.lineWidth = 1.5;
      ctx.beginPath(); ctx.moveTo(x1 + detW, cy); ctx.lineTo(x2 - detW, cy); ctx.stroke();
      ctx.setLineDash([]);

      // Detector blocks
      ctx.fillStyle = "rgba(56, 189, 248, 0.32)"; ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 1.8;
      ctx.fillRect(x1, cy - detH / 2, detW, detH); ctx.strokeRect(x1, cy - detH / 2, detW, detH);
      ctx.fillRect(x2 - detW, cy - detH / 2, detW, detH); ctx.strokeRect(x2 - detW, cy - detH / 2, detW, detH);

      // Source star
      ctx.fillStyle = "#f59e0b";
      ctx.beginPath(); ctx.arc(sx, cy, 5.5, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = "#e2e8f0"; ctx.font = "11px monospace"; ctx.textAlign = "center";
      ctx.fillText(`Ch1 (${g.det_x_mm}×${g.det_y_mm} mm)`, x1 + detW / 2, cy - detH / 2 - 8);
      ctx.fillText(`Ch2 (${g.det_x_mm}×${g.det_y_mm} mm)`, x2 - detW / 2, cy - detH / 2 - 8);
      ctx.fillStyle = "#fbbf24";
      ctx.fillText(`511 keV (z=${g.source_offset_mm} mm)`, sx, cy + detH / 2 + 16);
      ctx.fillStyle = "#34d399";
      ctx.fillText(`L = ${g.separation_mm} mm · Ω₁=${g.solid_angle_det1_sr.toFixed(4)} sr · Ω₂=${g.solid_angle_det2_sr.toFixed(4)} sr · Ω_pair=${g.solid_angle_coinc_sr.toFixed(4)} sr`, w * 0.5, 16);
    } else {
      // Vertical 2-fold or 3-fold Muon Telescope stack with acceptance cone & sample muon rays
      const cx = w * 0.34;
      const topY = 26;
      const botY = h - 22;
      const padW = Math.max(70, Math.min(220, 60 + g.det_x_mm * 0.9));
      const padH = 12;
      const ys = g.n_planes >= 3 ? [topY, 0.5 * (topY + botY), botY] : [topY, botY];

      // Acceptance cone between top and bottom paddles
      ctx.fillStyle = "rgba(52, 211, 153, 0.13)";
      ctx.beginPath();
      ctx.moveTo(cx - padW / 2, topY + padH);
      ctx.lineTo(cx + padW / 2, topY + padH);
      ctx.lineTo(cx + padW / 2, botY);
      ctx.lineTo(cx - padW / 2, botY);
      ctx.closePath();
      ctx.fill();

      // Diagonal extreme rays
      ctx.strokeStyle = "rgba(245, 158, 11, 0.55)"; ctx.setLineDash([4, 3]); ctx.lineWidth = 1.3;
      ctx.beginPath();
      ctx.moveTo(cx - padW * 0.42, topY - 10); ctx.lineTo(cx + padW * 0.38, botY + 12);
      ctx.moveTo(cx + padW * 0.32, topY - 10); ctx.lineTo(cx - padW * 0.28, botY + 12);
      ctx.stroke();
      ctx.setLineDash([]);

      // Scintillator planes + PMT stubs
      ys.forEach((py, idx) => {
        ctx.fillStyle = "rgba(56, 189, 248, 0.34)"; ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 1.6;
        ctx.fillRect(cx - padW / 2, py, padW, padH); ctx.strokeRect(cx - padW / 2, py, padW, padH);
        ctx.fillStyle = "#94a3b8"; ctx.fillRect(cx + padW / 2, py + 2, 18, padH - 4);
        ctx.fillStyle = "#e2e8f0"; ctx.font = "10px monospace"; ctx.textAlign = "right";
        ctx.fillText(`Det ${idx + 1}`, cx - padW / 2 - 8, py + 9);
      });

      // Summary callout on right side
      const rx = w * 0.58;
      ctx.textAlign = "left"; ctx.font = "11px monospace";
      ctx.fillStyle = "#34d399"; ctx.fillText(`${g.n_planes}-Fold Muon Telescope (${g.det_x_mm}×${g.det_y_mm}×${g.det_thick_mm} mm, L=${g.separation_mm} mm)`, rx, 32);
      ctx.fillStyle = "#7dd3fc"; ctx.fillText(`Solid Angle Ω = ${g.solid_angle_coinc_sr.toFixed(4)} sr (${g.solid_angle_fraction_pct.toFixed(2)}% of 2π)`, rx, 54);
      ctx.fillStyle = "#e2e8f0"; ctx.fillText(`Geometric Factor G = ${g.geometric_factor_cm2_sr.toFixed(2)} cm²·sr`, rx, 76);
      ctx.fillStyle = "#fbbf24"; ctx.fillText(`R_true = ${g.r_true_hz.toFixed(3)} Hz (${(g.r_true_hz * 60).toFixed(1)} cpm) | R₁=${g.r1_singles_hz.toFixed(1)} Hz, R₂=${g.r2_singles_hz.toFixed(1)} Hz`, rx, 98);
      ctx.fillStyle = "#f472b6"; ctx.fillText(`R_acc = ${g.n_planes >= 3 ? "3τ²R₁R₂R₃" : "2τR₁R₂"} = ${g.r_acc_hz.toExponential(3)} Hz · T/R = ${g.true_to_random_ratio > 1e4 ? ">10⁴" : g.true_to_random_ratio.toFixed(1)}`, rx, 120);
    }
    drawWatermark(ctx, w, h);
  }

  const cSc = $("canvasCoincScatter");
  if (cSc && lastCoinc.scatter_sample?.length) {
    const { ctx, w, h } = prepCanvas(cSc);
    const pad = { left: 52, right: 16, top: 20, bottom: 28 };
    const plotW = w - pad.left - pad.right;
    const plotH = h - pad.top - pad.bottom;
    drawGrid(ctx, pad, plotW, plotH);

    const pts = lastCoinc.scatter_sample;
    const vMax = Math.max(50, ...pts.map((p) => Math.max(p[0], p[1]))) * 1.1;
    for (const [v1, v2, , isAcc] of pts) {
      const x = pad.left + (v1 / vMax) * plotW, y = pad.top + plotH - (v2 / vMax) * plotH;
      ctx.fillStyle = isAcc > 0.5 ? "rgba(239, 68, 68, 0.85)" : "rgba(56, 189, 248, 0.72)";
      ctx.beginPath(); ctx.arc(x, y, 2.5, 0, Math.PI * 2); ctx.fill();
    }
    ctx.fillStyle = "#94a3b8"; ctx.font = "11px monospace";
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, vMax, "mV", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, 0, vMax, "mV", 6);
    drawWatermark(ctx, w, h);
  }
}

/** v1.0.3 and older engines report the PET mode as "pet511". */
function isPetMode(mode) {
  return mode === "pet-511" || mode === "pet511";
}

function syncCoincModeVisibility() {
  const mode = $("selCoincMode")?.value || "muon-hodoscope";
  const isPet = mode === "pet-511";
  const isTomo = mode === "muon-tomography";
  $("wrapCoincAct")?.classList.toggle("hidden", !isPet);
  $("wrapCoincOff")?.classList.toggle("hidden", !isPet);
  $("wrapCoincPlanes")?.classList.toggle("hidden", isPet || isTomo);
  const tw = $("wrapTomoCtrls");
  if (tw) {
    tw.classList.toggle("hidden", !isTomo);
    tw.style.display = isTomo ? "inline-flex" : "none";
  }
}

function renderCoincMetrics() {
  if (!lastCoinc) return;
  const data = lastCoinc;
  const fit = data.tof_fit;
  const g = data.geometry;
  const isPet = isPetMode(data.mode);
  const fmtRate = (r) => (r >= 100 ? r.toFixed(1) : r >= 0.1 ? r.toFixed(3) : r.toExponential(2));
  const angDeg = fit && g ? (Math.atan((299.792 * fit.sigma_ns) / Math.max(1, g.separation_mm)) * 180 / Math.PI) : 0;
  const timingCard = isPet
    ? `<div class="metric-card"><span>${t("metricCtr")}</span><strong>${fit ? fit.fwhm_ps.toFixed(1) + " ps" : "—"}</strong><small>${fit ? `LOR Δz = ${fit.lor_spatial_fwhm_mm.toFixed(1)} mm · R²=${fit.r_squared.toFixed(3)}` : "—"}</small></div>`
    : `<div class="metric-card"><span>${currentLang === "tr" ? "TOF σ_t / Açısal Δθ" : "TOF σ_t / Angular Δθ"}</span><strong>${fit ? fit.sigma_ns.toFixed(3) + " ns" : "—"}</strong><small>${fit ? `Δθ ≈ ${angDeg.toFixed(1)}° · R²=${fit.r_squared.toFixed(3)}` : "—"}</small></div>`;
  const rateCard = isPet
    ? `<div class="metric-card"><span>R_true / NECR</span><strong>${g ? fmtRate(g.r_true_hz) + " Hz" : "—"}</strong><small>${g ? `NECR = ${fmtRate(g.necr_hz)} Hz · Accept ${data.geometric_acceptance_pct.toFixed(1)}%` : ""}</small></div>`
    : `<div class="metric-card"><span>${currentLang === "tr" ? "R_true (Müon Hızı)" : "R_true (Muon Rate)"}</span><strong>${g ? (g.r_true_hz * 60).toFixed(2) + " cpm" : "—"}</strong><small>${g ? `${fmtRate(g.r_true_hz)} Hz · Accept ${data.geometric_acceptance_pct.toFixed(1)}%` : ""}</small></div>`;
  const clipTag = data.clipped_pulses > 0 ? ` · Clip:${data.clipped_pulses}` : "";
  $("coincMetrics").innerHTML = `
    <div class="metric-card"><span>${t("metricTofMean")}</span><strong>${fit ? fit.mean_dt_ns.toFixed(3) + " ns" : "—"}</strong><small>${currentLang === "tr" ? "Beklenen" : "Expected"}: ${data.expected_dt_ns.toFixed(3)} ns</small></div>
    ${timingCard}
    <div class="metric-card"><span>${currentLang === "tr" ? "Katı Açı Ω / G" : "Solid Angle Ω / G"}</span><strong>${g ? g.solid_angle_coinc_sr.toFixed(4) + " sr" : "—"}</strong><small>${g ? `G = ${g.geometric_factor_cm2_sr.toFixed(2)} cm²·sr · Ω/2π = ${g.solid_angle_fraction_pct.toFixed(2)}%` : ""}</small></div>
    ${rateCard}
    <div class="metric-card"><span>${t("metricRandRate")}</span><strong>${g ? fmtRate(g.r_acc_hz) + " Hz" : data.analytic_random_rate_hz.toFixed(4) + " Hz"}</strong><small>${g ? `R₁=${g.r1_singles_hz.toFixed(0)} · R₂=${g.r2_singles_hz.toFixed(0)} Hz${clipTag}` : ""}</small></div>`;
}

async function runCoincStudy() {
  const btn = $("btnRunCoinc");
  btn.disabled = true;
  btn.textContent = t("btnRunning");
  const isLatest = claimRun("coinc");
  try {
    const res = await fetch("/api/coinc", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        mode: $("selCoincMode").value,
        separation_mm: Number($("inpCoincSep").value) || 300,
        source_offset_mm: Number($("inpCoincOff").value) || 0,
        coincidence_window_ns: Number($("inpCoincWin").value) || 20,
        discriminator: $("selCoincDisc").value,
        events: Number($("inpCoincEvents").value) || 10000,
        det_x_mm: Number($("inpCoincDetX")?.value) || undefined,
        det_y_mm: Number($("inpCoincDetY")?.value) || undefined,
        det_thick_mm: Number($("inpCoincThick")?.value) || undefined,
        n_planes: Number($("selCoincPlanes")?.value) || 2,
        source_activity_bq: (Number($("inpCoincActKbq")?.value) || 370) * 1000,
        background_rate_hz: Number($("inpCoincBgHz")?.value) ?? undefined,
        sensor_id: $("selCoincSensor")?.value || undefined,
        target_material: $("selTomoMat")?.value || "Pb",
        target_thick_mm: Number($("inpTomoThick")?.value) || 50,
        muon_momentum_mev_c: Number($("inpTomoMom")?.value) || 3000,
        tracker_spacing_mm: Number($("inpTomoTrkSep")?.value) || 120,
        pulse_stretch_ns: Number($("inpCoincStretchNs")?.value) || 25,
        mcu_capture_latency_us: Number($("inpCoincMcuUs")?.value) || 2.5,
        embedded_material: $("selTomoObjMat")?.value || "none",
        embedded_center_mm: [
          Number($("inpTomoObjX")?.value) || 0,
          Number($("inpTomoObjY")?.value) || 0,
          Number($("inpTomoObjZ")?.value) || 0,
        ],
        embedded_size_mm: (() => {
          const s = Number($("inpTomoObjSize")?.value) || 60;
          return [s, s, s];
        })(),
        voxel_dims: [16, 16, 12],
      }),
    });
    const data = await res.json();
    if (!isLatest()) return;
    if (!res.ok) throw new Error(data.error || "Coincidence run failed");
    lastCoinc = data;
    renderCoincMetrics();
    renderHardwareAndTomography();
    drawCoincPlots();
    drawTomographyPlots();
    setAdvisory(`✓ ${t("lblCoincidence")} (${data.mode}) · ${data.advisories.join(" · ")}`);
  } catch (err) {
    if (!isLatest()) return;
    setAdvisory(`${tf("errOf", { what: t("lblCoincidence") })}: ${err.message}`, "err-text");
  } finally {
    btn.disabled = false;
    btn.textContent = t("btnRunCoinc");
  }
}

function setupGlobalDragDrop() {
  let dragDepth = 0;
  const overlay = $("dropOverlay");
  window.addEventListener("dragenter", (e) => {
    if (!e.dataTransfer?.types?.includes("Files")) return;
    e.preventDefault();
    dragDepth += 1;
    overlay.classList.remove("hidden");
  });
  window.addEventListener("dragover", (e) => {
    if (!e.dataTransfer?.types?.includes("Files")) return;
    e.preventDefault();
  });
  window.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) overlay.classList.add("hidden");
  });
  window.addEventListener("drop", (e) => {
    e.preventDefault();
    dragDepth = 0;
    overlay.classList.add("hidden");
    if (e.dataTransfer?.files?.length) {
      uploadExternalFiles(e.dataTransfer.files);
    }
  });
}

// ---- run history (last 20 archived runs) + side-by-side comparison
const HIST_LIMIT = 20;

function flattenNumbers(value, prefix = "", out = {}) {
  if (typeof value === "number" && Number.isFinite(value)) out[prefix] = value;
  else if (Array.isArray(value)) {
    if (value.length <= 16) value.forEach((v, i) => flattenNumbers(v, `${prefix}[${i}]`, out));
  } else if (value && typeof value === "object") {
    for (const [k, v] of Object.entries(value)) flattenNumbers(v, prefix ? `${prefix}.${k}` : k, out);
  }
  return out;
}

function fmtNum(x) {
  if (x === undefined) return "–";
  return Number.isInteger(x) ? String(x) : Number(x.toPrecision(6)).toString();
}

const BENCH_BADGE = {
  // Machine verdicts (API/JSON) stay PASS/FAIL/...; only the displayed label is translated.
  PASS: ["benchStPass", "#1a7f37"],
  FAIL: ["benchStFail", "#cf222e"],
  BLOCKED: ["benchStBlocked", "#9a6700"],
  NOT_EVALUATED: ["benchStNotEval", "#6e7781"],
  UNKNOWN: ["benchStUnknown", "#6e7781"],
};

// Validation dashboard: GET /api/benchmarks (derived from VALIDATION.md + benchmark.json).
async function loadBenchmarks() {
  const box = $("benchTable");
  try {
    const res = await fetch("/api/benchmarks");
    const data = await readJson(res);
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    const c = data.counts || {};
    $("benchSummary").textContent = `${t("benchStPass")} ${c.PASS || 0} · ${t("benchStFail")} ${c.FAIL || 0} · ${t("benchStBlocked")} ${c.BLOCKED || 0} · ${t("benchStNotEval")} ${c.NOT_EVALUATED || 0} / ${c.total || 0}`;
    const rank = { FAIL: 0, BLOCKED: 1, NOT_EVALUATED: 2, UNKNOWN: 3, PASS: 4 };
    const rows = (data.benchmarks || []).slice().sort((a, b) => rank[a.verdict] - rank[b.verdict] || a.id.localeCompare(b.id));
    const src = (b) => {
      const doi = (b.dois || []).map((d) => `<a href="https://doi.org/${encodeURI(d)}" target="_blank" rel="noopener">DOI ${escapeHtml(d)}</a>`);
      const text = (b.sources || []).slice(0, 4).map((s) => escapeHtml(s.length > 140 ? s.slice(0, 140) + "…" : s));
      return (doi.length ? doi.join("<br>") + "<br>" : `<em>${escapeHtml(t("benchNoDoi"))}</em><br>`) + text.join("<br>");
    };
    box.innerHTML = `<table class="hist-table"><thead><tr>${["benchColId", "benchColBench", "benchColResult", "benchColReason", "benchColDate", "benchColSource"].map((k) => `<th>${escapeHtml(t(k))}</th>`).join("")}</tr></thead><tbody>${rows
      .map((b) => {
        const [labelKey, color] = BENCH_BADGE[b.verdict] || BENCH_BADGE.UNKNOWN;
        const label = t(labelKey);
        const st = b.status_text && b.status_text.toUpperCase() !== b.verdict ? `<div class="small muted">${escapeHtml(b.status_text)}</div>` : "";
        return `<tr><td><code>${escapeHtml(b.id)}</code></td><td>${escapeHtml(b.title || "")}</td><td><strong style="color:${color}">${label}</strong>${st}</td><td class="small">${escapeHtml(b.reason || "")}</td><td>${escapeHtml(b.date || t("benchNoDate"))}</td><td class="small">${src(b)}</td></tr>`;
      })
      .join("")}</tbody></table>`;
  } catch (err) {
    box.innerHTML = `<p class="err-text small">${escapeHtml(err.message)}</p>`;
  }
}

async function loadHistory() {
  const list = $("histList");
  try {
    const res = await fetch("/api/runs");
    const data = await readJson(res);
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    const runs = (data.runs || [])
      .filter((r) => !r.problem)
      .sort((a, b) => b.created_unix - a.created_unix)
      .slice(0, HIST_LIMIT);
    if (!runs.length) {
      list.innerHTML = `<p class="small muted">${escapeHtml(t("histNone"))}</p>`;
    } else {
      list.innerHTML = `<table class="hist-table"><thead><tr><th></th><th>${escapeHtml(t("histColRun"))}</th><th>${escapeHtml(t("histColKind"))}</th><th>${escapeHtml(t("histColProject"))}</th><th>${escapeHtml(t("histColTime"))}</th></tr></thead><tbody>${runs
        .map(
          (r) =>
            `<tr><td><input type="checkbox" class="hist-pick" value="${escapeHtml(r.run_id)}" /></td><td>${escapeHtml(r.run_id)}${r.pinned ? " 📌" : ""}</td><td>${escapeHtml(r.kind || "")}</td><td>${escapeHtml(r.project_name || r.label || "")}</td><td>${escapeHtml(new Date(r.created_unix * 1000).toLocaleString())}</td></tr>`
        )
        .join("")}</tbody></table>`;
    }
  } catch (err) {
    list.innerHTML = `<p class="err-text small">${escapeHtml(t("histLoadFail"))}: ${escapeHtml(err.message)}</p>`;
  }
  // in-flight jobs (8787 job API only; silent on the legacy server)
  try {
    const res = await fetch("/api/jobs");
    const jobs = res.ok ? (await res.json()).jobs || [] : [];
    const active = jobs.filter((j) => j.status === "queued" || j.status === "running");
    $("histJobs").innerHTML = active.length
      ? `${escapeHtml(t("histJobs"))}: ${active.map((j) => `#${j.job_id} ${escapeHtml(j.kind)} ${escapeHtml(j.status)}`).join(" · ")}`
      : "";
  } catch {
    $("histJobs").innerHTML = "";
  }
}

async function fetchRunMetrics(id) {
  for (const name of ["report.json", "sweep.json"]) {
    const res = await fetch(`/api/run/${encodeURIComponent(id)}/file/${name}`);
    if (res.ok) return flattenNumbers(await res.json());
  }
  throw new Error(`${id}: no report`);
}

async function compareSelectedRuns() {
  const ids = [...document.querySelectorAll(".hist-pick:checked")].map((x) => x.value);
  const msg = $("histMsg");
  if (ids.length !== 2) {
    msg.textContent = t("histPick2");
    return;
  }
  msg.textContent = "…";
  try {
    const [a, b] = await Promise.all(ids.map(fetchRunMetrics));
    const onlyDiff = $("histOnlyDiff").checked;
    const keys = [...new Set([...Object.keys(a), ...Object.keys(b)])].sort();
    const rows = keys
      .filter((k) => !onlyDiff || a[k] !== b[k])
      .map((k) => {
        const d = a[k] !== undefined && b[k] !== undefined ? b[k] - a[k] : undefined;
        const rel = d !== undefined && a[k] !== 0 ? ` (${((d / Math.abs(a[k])) * 100).toFixed(2)}%)` : "";
        return `<tr><td>${escapeHtml(k)}</td><td>${fmtNum(a[k])}</td><td>${fmtNum(b[k])}</td><td>${d === undefined ? "–" : escapeHtml(fmtNum(d) + rel)}</td></tr>`;
      });
    msg.textContent = "";
    $("histCmp").innerHTML = rows.length
      ? `<table class="hist-table"><thead><tr><th>${escapeHtml(t("histMetric"))}</th><th>${escapeHtml(ids[0])}</th><th>${escapeHtml(ids[1])}</th><th>${escapeHtml(t("histDelta"))}</th></tr></thead><tbody>${rows.join("")}</tbody></table>`
      : `<p class="small muted">${escapeHtml(t("histNoMetrics"))}</p>`;
  } catch (err) {
    msg.textContent = err.message;
  }
}

function setupHistory() {
  $("histRefresh")?.addEventListener("click", loadHistory);
  $("benchRefresh")?.addEventListener("click", loadBenchmarks);
  document.addEventListener("detforge:lang", () => {
    if ($("benchTable")?.firstChild) loadBenchmarks();
  });
  $("histCompare").addEventListener("click", compareSelectedRuns);
  $("histList").addEventListener("change", (e) => {
    if (!e.target.classList.contains("hist-pick")) return;
    const checked = document.querySelectorAll(".hist-pick:checked");
    if (checked.length > 2) e.target.checked = false;
  });
}

function setupViewportInteractions() {
  setupGlobalDragDrop();
  setupHistory();

  $("btnLangTr").addEventListener("click", () => applyLanguage("tr"));
  $("btnLangEn").addEventListener("click", () => applyLanguage("en"));
  $("inpGlobalUpload").addEventListener("change", (e) => {
    uploadExternalFiles(e.target.files);
    e.target.value = "";
  });

  document.querySelectorAll(".tab").forEach((tabEl) => {
    tabEl.addEventListener("click", () => {
      activateTab(tabEl.dataset.tab);
      if (tabEl.dataset.tab === "history") loadHistory();
      if (tabEl.dataset.tab === "bench") loadBenchmarks();
      if (tabEl.dataset.tab === "field" && !lastField) runFieldSim(true);
      if (tabEl.dataset.tab === "coinc" && !lastCoinc) runCoincStudy();
      if (tabEl.dataset.tab === "chain" && !lastChain) runSpiceChainStudy();
      if (tabEl.dataset.tab === "optics" && !lastOptics) runOpticsStudy();
      if (tabEl.dataset.tab === "daq" && !lastDaq) runDaqStudy();
      if (tabEl.dataset.tab === "imaging" && !lastImaging) runImagingStudy();
      if (tabEl.dataset.tab === "radiation" && !lastRadiation) runRadiationStudy();
      if (tabEl.dataset.tab === "neutron" && !lastNeutron) runNeutronStudy();
      if (tabEl.dataset.tab === "spectro" && !lastSpectro) runSpectroStudy();
      if (tabEl.dataset.tab === "optuq") { if (!lastOptuq) runOptuq(); if (!lastUqBudget) uqBudgetSyncThenRun(); }
      if (tabEl.dataset.tab === "suite") { if (!lastEngines) loadEnginesSuite(); if (!lastSemiMca) runSemiMcaStudy(); }
      if (tabEl.dataset.tab === "calib") { if (!$("txtCalibPoints")?.value?.trim()) loadFlexRayPreset(); if (!lastCalibFit) runCalibFitUi(); }
    });
  });

  const c3d = $("canvas3d");
  c3d.addEventListener("mousedown", (e) => {
    if (e.button !== 0 || e.shiftKey) return;
    cam.dragging = true;
    cam.lastX = e.clientX;
    cam.lastY = e.clientY;
  });
  window.addEventListener("mouseup", () => (cam.dragging = false));
  window.addEventListener("mousemove", (e) => {
    if (!cam.dragging) return;
    cam.yaw += (e.clientX - cam.lastX) * 0.01;
    cam.pitch = Math.max(-1.4, Math.min(1.4, cam.pitch + (e.clientY - cam.lastY) * 0.01));
    cam.lastX = e.clientX; cam.lastY = e.clientY;
    draw3D();
  });
  c3d.addEventListener("wheel", (e) => {
    e.preventDefault();
    cam.zoom = Math.max(0.4, Math.min(3.5, cam.zoom * (e.deltaY > 0 ? 0.92 : 1.09)));
    draw3D();
  }, { passive: false });
  $("btnResetCam").addEventListener("click", () => {
    cam.yaw = -0.62;
    cam.pitch = 0.36;
    cam.zoom = 1.0;
    window.dfCad3d?.resetPan?.();
    draw3D();
  });
  window.addEventListener("resize", drawAllPlots);
  watchCanvasSize();

  $("btnRunField").addEventListener("click", () => runFieldSim(false));
  $("btnRunSweep").addEventListener("click", runSweepStudy);
  $("btnSweepMode1d")?.addEventListener("click", () => setSweepMode("1d"));
  $("btnSweepMode2d")?.addEventListener("click", () => setSweepMode("2d"));
  $("btnRunSweep2d")?.addEventListener("click", runSweep2dStudy);
  $("selSweep2dMetric")?.addEventListener("change", drawSweep2dPlots);
  $("btnPresetVovTemp")?.addEventListener("click", () => {
    const isPmt = getActiveSensorObj()?.category === "pmt";
    if ($("selSweep2dX")) $("selSweep2dX").value = isPmt ? "V_bias" : "V_ov";
    if ($("inpSweep2dXVals")) $("inpSweep2dXVals").value = isPmt ? "780, 840, 900, 960" : "1.5, 2.5, 3.5, 4.5";
    if ($("selSweep2dY")) $("selSweep2dY").value = "T_op";
    if ($("inpSweep2dYVals")) $("inpSweep2dYVals").value = "253.15, 273.15, 293.15, 313.15";
    if ($("selSweep2dMetric")) $("selSweep2dMetric").value = "resolution_pct";
  });
  $("btnPresetLscintFwhm")?.addEventListener("click", () => {
    const isPmt = getActiveSensorObj()?.category === "pmt";
    if ($("selSweep2dX")) $("selSweep2dX").value = "L_scint";
    if ($("inpSweep2dXVals")) $("inpSweep2dXVals").value = "5, 10, 15, 20, 25";
    if ($("selSweep2dY")) $("selSweep2dY").value = isPmt ? "V_bias" : (project?.parameters?.V_bias ? "V_ov" : "R_f");
    if ($("inpSweep2dYVals")) $("inpSweep2dYVals").value = isPmt ? "820, 900, 960" : (project?.parameters?.V_bias ? "2.0, 3.0, 4.0" : "50, 100, 150");
    if ($("selSweep2dMetric")) $("selSweep2dMetric").value = "resolution_pct";
  });
  $("btnRunCoinc").addEventListener("click", runCoincStudy);
  $("btnRunChain").addEventListener("click", runSpiceChainStudy);
  $("btnRunOptics")?.addEventListener("click", runOpticsStudy);
  initOpticsTracksView();
  $("btnCompareOptics")?.addEventListener("click", runOpticsStudy);
  $("btnRunDaq")?.addEventListener("click", runDaqStudy);
  $("btnRunOptuq")?.addEventListener("click", runOptuq);
  $("btnDaqUseSpice")?.addEventListener("click", () => {
    if ($("selDaqSource")) $("selDaqSource").value = "analog_trace";
    runDaqStudy();
  });
  $("btnDaqPng")?.addEventListener("click", () => exportCanvasPng("canvasDaqWave", "detforge_daq_dsp_waveforms.png"));
  $("btnRunImaging")?.addEventListener("click", runImagingStudy);
  $("btnImgUploadCsv")?.addEventListener("click", () => $("inpImgCsvFile")?.click());
  $("btnImgImportRoot")?.addEventListener("click", runImagingImportRoot);
  $("inpImgCsvFile")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    await runImagingStudyFromCsv(await f.text(), f.name);
    ev.target.value = "";
  });
  $("btnImgPng")?.addEventListener("click", () => exportCanvasPng("canvasImgView", "detforge_imaging_view.png"));
  $("btnImgCsv")?.addEventListener("click", exportImagingCsv);
  $("selSemiMat")?.addEventListener("change", () => matchFieldFileToMaterial("selSemiField", "selSemiMat"));
  $("selFieldMat")?.addEventListener("change", () => {
    matchFieldFileToMaterial("selFieldFile", "selFieldMat");
    const depthDefaults = { si: 150, cdte: 500, czt: 2500, hpge: 5000 };
    const mat = $("selFieldMat")?.value;
    if (mat && depthDefaults[mat] && $("inpFieldDepth")) {
      $("inpFieldDepth").value = String(depthDefaults[mat]);
    }
  });
  $("selImgMode")?.addEventListener("change", () => { syncImagingMode(); if (lastImaging) runImagingStudy(); });
  $("rngImgSlice")?.addEventListener("input", () => {
    const lbl = $("imgSliceLabel");
    if (lbl) lbl.textContent = `${$("rngImgSlice").value} / ${$("rngImgSlice").max}`;
    drawImagingView();
    drawImagingProfiles();
  });
  $("selImgAxis")?.addEventListener("change", () => { drawImagingView(); drawImagingProfiles(); });
  $("selImgColormap")?.addEventListener("change", () => { drawImagingView(); drawImagingProfiles(); });
  syncImagingMode();
  $("btnRunRadiation")?.addEventListener("click", runRadiationStudy);
  $("btnRadPreset5yr")?.addEventListener("click", loadRadPreset5yr);
  $("btnRadAddStep")?.addEventListener("click", appendRadProfileStep);
  $("btnRadResetSteps")?.addEventListener("click", resetRadProfile);
  $("btnRadCsv")?.addEventListener("click", exportRadiationCsv);
  $("btnRadPng")?.addEventListener("click", () => exportCanvasPng("canvasRadDcr", "detforge_radiation_aging.png"));
  $("btnRunNeutron")?.addEventListener("click", runNeutronStudy);
  $("btnNeutUploadCsv")?.addEventListener("click", () => $("inpNeutCsvFile")?.click());
  $("inpNeutCsvFile")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    await runNeutronWaveformCsv(await f.text(), f.name);
    ev.target.value = "";
  });
  ["numNeutBase", "numNeutShortGate", "numNeutSplit"].forEach((id) => {
    $(id)?.addEventListener("change", () => {
      if (lastNeutronWaveformCsv) runNeutronWaveformCsv(lastNeutronWaveformCsv, lastNeutronWaveformName);
    });
  });
  $("btnNeutFomDemo")?.addEventListener("click", () => { loadNeutronFomDemo(); runNeutronStudy(); });
  $("btnNeutPng")?.addEventListener("click", () => exportCanvasPng("canvasNeutMain", "detforge_neutron_psd.png"));
  $("btnNeutCsv")?.addEventListener("click", exportNeutronCsv);
  $("selNeutMode")?.addEventListener("change", () => { syncNeutronMode(); runNeutronStudy(); });
  $("selNeutMat")?.addEventListener("change", () => { syncNeutronMode(); if (lastNeutron?.mode === "moderator_scan") runNeutronStudy(); });
  loadNeutronFomDemo();
  syncNeutronMode();
  $("btnRunSpectro")?.addEventListener("click", runSpectroStudy);
  $("selSpectroPreset")?.addEventListener("change", () => {
    const p = $("selSpectroPreset")?.value;
    if ($("numSpectroKevCh")) $("numSpectroKevCh").value = p === "norm" ? "1.4" : "0.73";
    runSpectroStudy();
  });
  $("btnSpectroScale")?.addEventListener("click", () => {
    spectroLogScale = !spectroLogScale;
    updateSpectroScaleButton();
    drawSpectroSpectrum();
  });
  $("btnSpectroPng")?.addEventListener("click", () => exportCanvasPng("canvasSpectroSpec", "detforge_spectro_n4242.png"));
  $("btnSpectroCsv")?.addEventListener("click", exportSpectroCsv);
  $("btnSpectroUpload")?.addEventListener("click", () => $("inpSpectroFile")?.click());
  $("inpSpectroFile")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    const isChn = /\.chn$/i.test(f.name);
    if (isChn) {
      await runSpectroStudyFromFile(arrayBufferToBase64(await f.arrayBuffer()), f.name, true);
    } else {
      await runSpectroStudyFromFile(await f.text(), f.name, false);
    }
    ev.target.value = "";
  });
  $("btnSpectroN42Upload")?.addEventListener("click", () => $("inpSpectroN42File")?.click());
  $("inpSpectroN42File")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    const text = await f.text();
    if ($("txtSpectroN42Xml")) $("txtSpectroN42Xml").value = text;
    await importSpectroN42Xml(text);
    ev.target.value = "";
  });
  $("btnSpectroN42Download")?.addEventListener("click", downloadSpectroN42);
  $("btnSpectroN42Parse")?.addEventListener("click", () => importSpectroN42Xml());
  $("selSpectroPeakIso")?.addEventListener("change", () => {
    const iso = $("selSpectroPeakIso")?.value || "";
    const p = lastSpectro?.peaks?.[spectroSelectedPeak];
    if (iso && p && $("inpSpectroPeakLabel")) {
      $("inpSpectroPeakLabel").value = `${iso} (${Number(p.energy_kev).toFixed(1)} keV)`;
    }
  });
  $("btnSpectroApplyLabel")?.addEventListener("click", applySpectroPeakLabel);
  $("btnSpectroClearLabels")?.addEventListener("click", clearSpectroPeakLabels);
  $("canvasSpectroSpec")?.addEventListener("click", (ev) => {
    const geom = spectroLastPlotGeom;
    const peaks = lastSpectro?.peaks || [];
    if (!geom || !peaks.length) return;
    const rect = ev.currentTarget.getBoundingClientRect();
    const clickX = ev.clientX - rect.left;
    const frac = (clickX - geom.pad.left) / Math.max(1, geom.plotW);
    if (frac < 0 || frac > 1) return;
    const clickE = geom.xMin + frac * (geom.xMax - geom.xMin);
    let bestIdx = -1;
    let bestDist = Infinity;
    peaks.forEach((p, idx) => {
      const dist = Math.abs(Number(p.energy_kev) - clickE);
      if (dist < bestDist) {
        bestDist = dist;
        bestIdx = idx;
      }
    });
    if (bestIdx >= 0 && bestDist <= Math.max(35, (geom.xMax - geom.xMin) * 0.04)) {
      selectSpectroPeak(bestIdx);
    }
  });
  updateSpectroScaleButton();
  $("btnRunSemiMca").addEventListener("click", runSemiMcaStudy);
  $("btnSemiPng").addEventListener("click", () => exportCanvasPng("canvasSemiMca", "detforge_semi_3d_mca.png"));
  $("chkShowRamoPhi")?.addEventListener("change", drawSemiMcaPlots);
  $("btnRunRoot").addEventListener("click", runRootInspectStudy);
  $("btnRunComsol").addEventListener("click", runComsolBatchStudy);
  $("btnCalibPreset")?.addEventListener("click", loadFlexRayPreset);
  $("btnRunCalibFit")?.addEventListener("click", runCalibFitUi);
  $("btnRunHoldout")?.addEventListener("click", runCalibHoldoutUi);
  $("selCalibMode")?.addEventListener("change", syncHoldoutButton);
  syncHoldoutButton();
  $("btnApplyCalib")?.addEventListener("click", applyCalibToProject);
  $("inpCalibFile")?.addEventListener("change", handleCalibFileUpload);
  setupUserCompareInteractions();
  setupUqBudgetInteractions();
  setupValidationStatusInteractions();
  $("btnRunHwBridge")?.addEventListener("click", runHardwareBridgeUi);
  $("btnHwDemoPmt")?.addEventListener("click", loadHwDemoPmt);
  $("btnHwDemoStm32")?.addEventListener("click", loadHwDemoStm32);
  $("btnLiveSerial")?.addEventListener("click", toggleLiveSerialDaq);
  $("btnLiveSim")?.addEventListener("click", toggleLiveSimDaq);
  $("btnLiveClear")?.addEventListener("click", clearLiveDaq);
  $("btnLiveToHv")?.addEventListener("click", transferLiveDaqToHv);
  $("inpHwCsvFile")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    if ($("txtHwCsv")) $("txtHwCsv").value = await f.text();
    setAdvisory(tf("msgHwCsvLoaded", { name: f.name }));
    runHardwareBridgeUi();
  });
  $("btnEnginesMenu")?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    const m = $("enginesPopover");
    $("filePopover")?.classList.add("hidden");
    $("helpPopover")?.classList.add("hidden");
    m?.classList.toggle("hidden");
    if (!lastEngines) loadEnginesSuite(); else renderEnginesPopover();
  });
  $("btnFileMenu")?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    $("enginesPopover")?.classList.add("hidden");
    $("helpPopover")?.classList.add("hidden");
    $("filePopover")?.classList.toggle("hidden");
  });
  $("btnHelpMenu")?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    $("enginesPopover")?.classList.add("hidden");
    $("filePopover")?.classList.add("hidden");
    $("helpPopover")?.classList.toggle("hidden");
  });
  $("btnThemeToggle")?.addEventListener("click", toggleTheme);
  $("btnStartTour")?.addEventListener("click", () => {
    closeAllDropdowns();
    startTour(0);
  });
  $("btnHelpQuickSearch")?.addEventListener("click", () => {
    closeAllDropdowns();
    openTabSearch();
  });
  $("btnTourSkip")?.addEventListener("click", () => closeTour(true));
  $("btnTourClose")?.addEventListener("click", () => closeTour(true));
  $("btnTourPrev")?.addEventListener("click", () => {
    if (tourIndex > 0) {
      tourIndex -= 1;
      renderTourStep();
    }
  });
  $("btnTourNext")?.addEventListener("click", () => {
    if (tourIndex < TOUR_STEPS.length - 1) {
      tourIndex += 1;
      renderTourStep();
    } else {
      closeTour(true);
    }
  });
  $("btnTabSearch")?.addEventListener("click", openTabSearch);
  $("btnCloseTabSearch")?.addEventListener("click", closeTabSearch);
  $("tabSearchModal")?.addEventListener("click", (ev) => {
    if (ev.target === $("tabSearchModal")) closeTabSearch();
  });
  $("inpTabSearch")?.addEventListener("input", (ev) => {
    tabSearchSelIdx = 0;
    renderTabSearchList(ev.target.value);
  });
  $("inpTabSearch")?.addEventListener("keydown", (ev) => {
    if (ev.key === "ArrowDown") {
      ev.preventDefault();
      if (tabSearchMatches.length) {
        tabSearchSelIdx = (tabSearchSelIdx + 1) % tabSearchMatches.length;
        renderTabSearchList($("inpTabSearch").value);
      }
    } else if (ev.key === "ArrowUp") {
      ev.preventDefault();
      if (tabSearchMatches.length) {
        tabSearchSelIdx = (tabSearchSelIdx - 1 + tabSearchMatches.length) % tabSearchMatches.length;
        renderTabSearchList($("inpTabSearch").value);
      }
    } else if (ev.key === "Enter") {
      ev.preventDefault();
      const chosen = tabSearchMatches[tabSearchSelIdx] || tabSearchMatches[0];
      if (chosen) {
        closeTabSearch();
        jumpToTab(chosen.id);
      }
    } else if (ev.key === "Escape") {
      ev.preventDefault();
      closeTabSearch();
    }
  });
  $("btnTogglePanels")?.addEventListener("click", () => {
    const wb = document.querySelector(".workbench");
    if (!wb) return;
    const focused = wb.classList.toggle("focus-mode");
    const b = $("btnTogglePanels");
    if (b) b.textContent = focused ? (currentLang === "tr" ? "▶ Paneller" : "▶ Panels") : (currentLang === "tr" ? "◀ Paneller" : "◀ Panels");
    setTimeout(drawAllPlots, 60);
  });
  $("btnToggleInspector")?.addEventListener("click", () => {
    const wb = document.querySelector(".workbench");
    if (!wb) return;
    wb.classList.toggle("inspector-collapsed");
    setTimeout(drawAllPlots, 60);
  });
  $("catBtnBasic")?.addEventListener("click", () => setActiveCategory("basic", true));
  $("catBtnGeo")?.addEventListener("click", () => setActiveCategory("geo", true));
  $("catBtnElec")?.addEventListener("click", () => setActiveCategory("elec", true));
  $("catBtnSpec")?.addEventListener("click", () => setActiveCategory("spec", true));
  $("catBtnAdv")?.addEventListener("click", () => setActiveCategory("adv", true));
  $("catBtnStudy")?.addEventListener("click", () => setActiveCategory("study", true));
  $("catBtnTools")?.addEventListener("click", () => setActiveCategory("tools", true));
  $("catBtnAll")?.addEventListener("click", () => {
    const cur = document.querySelector(".tabbar .tab.active")?.dataset?.tab || "3d";
    const backCat = BASIC_TABS.includes(cur) ? "basic" : categoryOfTab(cur);
    setActiveCategory(activeCategory === "all" ? backCat : "all", false);
  });
  loadRecentTabs();
  setActiveCategory("basic", false);
  document.addEventListener("click", (ev) => {
    if (!ev.target.closest(".dropdown-wrap")) closeAllDropdowns();
  });
  document.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && !ev.altKey && ev.key.toLowerCase() === "k") {
      ev.preventDefault();
      openTabSearch();
      return;
    }
    if (ev.key === "Escape") {
      closeAllDropdowns();
      closeTabSearch();
      if (tourOpen) closeTour(true);
      $("aboutModal")?.classList.add("hidden");
      $("diagDrawer")?.classList.add("hidden");
      $("wizardModal")?.classList.add("hidden");
      $("saveProjectModal")?.classList.add("hidden");
      $("addCompModal")?.classList.add("hidden");
    }
  });
  $("btnNewWizard")?.addEventListener("click", () => { closeAllDropdowns(); openWizardModal(); });
  $("btnCloseWizard")?.addEventListener("click", () => $("wizardModal")?.classList.add("hidden"));
  $("selWizTemplate")?.addEventListener("change", updateWizardTemplatePreview);
  $("btnCreateWizard")?.addEventListener("click", createWizardExperiment);
  $("btnSaveProject")?.addEventListener("click", () => { closeAllDropdowns(); openSaveProjectModal(); });
  $("btnCloseSaveProj")?.addEventListener("click", () => $("saveProjectModal")?.classList.add("hidden"));
  $("btnConfirmSaveProj")?.addEventListener("click", confirmSaveProject);
  $("btnOpenAddComp")?.addEventListener("click", openAddComponentModal);
  $("btnCloseAddComp")?.addEventListener("click", () => $("addCompModal")?.classList.add("hidden"));
  $("selCompCategory")?.addEventListener("change", () => renderCompParamFields($("selCompCategory").value));
  $("btnConfirmAddComp")?.addEventListener("click", confirmAddCatalogComponent);
  $("btnToggleRunTable")?.addEventListener("click", () => {
    $("mcaHistoryTableWrap")?.classList.toggle("hidden");
    renderRunHistoryTable();
  });
  $("btnExportHistoryCsv")?.addEventListener("click", exportRunHistoryCsv);
  $("btnExportHistoryLatex")?.addEventListener("click", exportRunHistoryLatex);
  $("btnLabDemoHv")?.addEventListener("click", () => loadLabScanDemo("hv-plateau"));
  $("btnLabDemoTh")?.addEventListener("click", () => loadLabScanDemo("threshold-scan"));
  $("inpLabScanCsv")?.addEventListener("change", uploadLabScanCsvFile);
  $("btnRunLabScan")?.addEventListener("click", runLabScanUi);
  $("btnApplyLabHv")?.addEventListener("click", applyRecommendedLabHv);
    $("btnClearHistory")?.addEventListener("click", () => { runHistory = []; selectedHistoryIds.clear(); renderRunHistoryBar(); drawMcaPlot(); });
  document.querySelectorAll("[data-comp-preset]").forEach((btn) => {
    btn.addEventListener("click", () => applyCompPreset(btn.dataset.compPreset));
  });
    $("btnDiagBadge")?.addEventListener("click", () => $("diagDrawer")?.classList.toggle("hidden"));
  $("btnCloseDiag")?.addEventListener("click", () => $("diagDrawer")?.classList.add("hidden"));
    $("btnAbout")?.addEventListener("click", () => {
      $("aboutModal")?.classList.remove("hidden");
      loadAboutVersion();
    });
  $("btnCloseAbout")?.addEventListener("click", () => $("aboutModal")?.classList.add("hidden"));
  $("aboutModal")?.addEventListener("click", (ev) => {
    if (ev.target === $("aboutModal")) $("aboutModal").classList.add("hidden");
  });
  $("chkPlotWatermark")?.addEventListener("change", (ev) => {
    showPlotWatermarks = Boolean(ev.target.checked);
    drawAllPlots();
  });
  $("btnShutdown").addEventListener("click", async () => {
    try {
      await fetch("/api/shutdown", { method: "POST" });
      setAdvisory(t("msgServerStopped"));
      $("btnShutdown").disabled = true;
    } catch (_) {}
  });
  $("btnChainPng").addEventListener("click", () => exportCanvasPng("canvasChainWave", "detforge_spice_chain.png"));
  $("btnSyncG4Chain").addEventListener("click", () => {
    const q = lastRun?.report?.analysis?.mean_charge_pc;
    if (q && q > 0) {
      $("inpChainQ1").value = q.toFixed(1);
      $("inpChainQ2").value = (q * 0.92).toFixed(1);
      setAdvisory(`✓ ${tf("msgSyncedCharge", { q: q.toFixed(1) })}`);
      runSpiceChainStudy();
    } else {
      setAdvisory(t("msgRunG4First"), "warn-text");
    }
  });
  $("btnExportLatex").addEventListener("click", exportAcademicLatex);
  $("btnExportBundle")?.addEventListener("click", () => { closeAllDropdowns(); exportReproducibleBundle(); });
  $("btnToggle3dMode").addEventListener("click", () => {
    solid3dMode = !solid3dMode;
    $("btnToggle3dMode").textContent = solid3dMode ? t("btnSolid3d") : t("btnWire3d");
    draw3D();
  });
  $("btn3dPng").addEventListener("click", () => exportCanvasPng("canvas3d", "detforge_3d_geometry.png"));
  $("btnToggleFeatureTree")?.addEventListener("click", () => {
    const panel = $("featureTreePanel");
    if (panel) {
      panel.classList.toggle("hidden");
      window.dfCad3d?.refreshPanel?.();
      requestAnimationFrame(() => draw3D());
    }
  });
  $("btnSpicePng").addEventListener("click", () => exportCanvasPng("canvasSpice", "detforge_spice_waveform.png"));
  $("btnSpiceCsv").addEventListener("click", () => {
    const wf = lastRun?.report?.sample_waveform; if (!wf?.t_ns?.length) return;
    const rows = ["t_ns,current_ua,voltage_mv", ...wf.t_ns.map((tv, i) => `${tv.toFixed(4)},${wf.current_ua[i].toFixed(4)},${wf.voltage_mv[i].toFixed(4)}`)];
    downloadBlob("detforge_spice_waveform.csv", rows.join("\n") + "\n", "text/csv;charset=utf-8");
  });
  $("btnMcaAxisMode")?.addEventListener("click", () => {
    mcaKevMode = !mcaKevMode;
    $("btnMcaAxisMode").textContent = mcaKevMode ? "X: keV" : "X: mV";
    if (lastRun) renderRunResults();
    else drawMcaPlot();
  });
  $("chkMcaMarkers")?.addEventListener("change", drawMcaPlot);
  $("btnMcaScale").addEventListener("click", () => {
    mcaLogScale = !mcaLogScale;
    $("btnMcaScale").textContent = mcaLogScale ? "Y: Log" : "Y: Lin";
    drawMcaPlot();
  });
  $("inpExpUpload").addEventListener("change", async (e) => {
    const f = e.target.files?.[0]; if (!f) return;
    await runExpCompare(await f.text(), f.name); e.target.value = "";
  });
  $("btnExpDemo").addEventListener("click", runDemoLabOverlay);
  $("btnExpClear").addEventListener("click", () => {
    lastExpCompare = null; $("btnExpClear").classList.add("hidden"); drawMcaPlot();
  });
  $("btnMcaPng").addEventListener("click", () => exportCanvasPng("canvasMca", "detforge_mca_spectrum.png"));
  $("btnApplyDeadTime")?.addEventListener("click", applyDeadTimeFromMcaPanel);
  $("btnStoreBgRun")?.addEventListener("click", storeCurrentMcaAsBackground);
  $("btnClearBgRun")?.addEventListener("click", clearStoredMcaBackground);
  $("btnAutoPickPeaks")?.addEventListener("click", autoPickSpectroscopyPeaks);
  $("btnRunSpecAnalyze")?.addEventListener("click", runSpectroscopyAnalyzeUi);
  $("btnMcaCsv").addEventListener("click", () => {
    const m = lastRun?.report?.analysis?.mca; if (!m?.counts?.length) return;
    const rows = ["bin_mv,sim_counts,fit_counts", ...m.counts.map((c, i) => `${m.bin_centers_mv[i].toFixed(3)},${c},${(m.fit_curve?.[i] ?? 0).toFixed(3)}`)];
    downloadBlob("detforge_mca_spectrum.csv", rows.join("\n") + "\n", "text/csv;charset=utf-8");
  });
  $("btnTofScale").addEventListener("click", () => {
    tofLogScale = !tofLogScale;
    $("btnTofScale").textContent = tofLogScale ? "Y: Log" : "Y: Lin";
    drawCoincPlots();
  });
  $("btnCoincVcd").addEventListener("click", exportCoincVcd);
  $("btnTofPng").addEventListener("click", () => exportCanvasPng("canvasTof", "detforge_tof_spectrum.png"));
  $("btnCoincCsv").addEventListener("click", () => {
    if (!lastCoinc?.tof_counts?.length) return;
    const rows = ["dt_ns,counts,fit", ...lastCoinc.tof_counts.map((c, i) => `${lastCoinc.tof_bin_centers_ns[i].toFixed(4)},${c},${(lastCoinc.tof_fit_curve?.[i] ?? 0).toFixed(4)}`)];
    downloadBlob(`detforge_tof_${lastCoinc.mode}.csv`, rows.join("\n") + "\n", "text/csv;charset=utf-8");
  });

  attachHoverTooltip("canvasSpice", (x, y, w, h) => {
    const wf = lastRun?.report?.sample_waveform; if (!wf?.t_ns?.length) return null;
    if (x < 58 || x > w - 54 || y < 20 || y > h - 28) return null;
    const frac = (x - 58) / (w - 112);
    const idx = Math.min(wf.t_ns.length - 1, Math.max(0, Math.round(frac * (wf.t_ns.length - 1))));
    return `t = ${wf.t_ns[idx].toFixed(2)} ns\nV_out = ${wf.voltage_mv[idx].toFixed(2)} mV\nI_det = ${wf.current_ua[idx].toFixed(2)} µA`;
  });
  attachHoverTooltip("canvasMca", (x, y, w, h) => {
    const an = lastRun?.report?.analysis;
    const m = an?.mca; if (!m?.counts?.length) return null;
    if (x < 50 || x > w - 16 || y < 20 || y > h - 28) return null;
    const idx = Math.min(m.counts.length - 1, Math.max(0, Math.floor(((x - 50) / (w - 66)) * m.counts.length)));
    const mv = m.bin_centers_mv[idx];
    const hasCal = Boolean(lastSpecAnalyze?.calibration) || an.energy_scale_kev_per_mv > 0;
    const kevTxt = hasCal ? ` (${mvToCalibratedKev(mv, an).toFixed(1)} keV)` : "";
    let s = `Bin: ${mv.toFixed(1)} mV${kevTxt}\nSim: ${m.counts[idx]}`;
    if (lastSpecAnalyze?.background?.net_counts?.[idx] != null) {
      s += `\nNet (N-αB): ${lastSpecAnalyze.background.net_counts[idx].toFixed(1)} ± ${lastSpecAnalyze.background.net_uncertainties[idx].toFixed(1)}`;
    }
    if (lastExpCompare) s += `\nExp: ${lastExpCompare.aligned_exp_counts[idx].toFixed(1)}\nPull: ${lastExpCompare.pull_residuals[idx].toFixed(2)} σ`;
    return s;
  });
  attachHoverTooltip("canvasTof", (x, y, w, h) => {
    if (!lastCoinc?.tof_counts?.length) return null;
    if (x < 48 || x > w - 16 || y < 20 || y > h - 28) return null;
    const idx = Math.min(lastCoinc.tof_counts.length - 1, Math.max(0, Math.floor(((x - 48) / (w - 64)) * lastCoinc.tof_counts.length)));
    return `Δt = ${lastCoinc.tof_bin_centers_ns[idx].toFixed(3)} ns\nCounts = ${lastCoinc.tof_counts[idx]}\nFit = ${(lastCoinc.tof_fit_curve?.[idx] ?? 0).toFixed(1)}`;
  });
  $("selCoincMode").addEventListener("change", (e) => {
    if (e.target.value === "muon-tomography") {
      $("inpCoincSep").value = "200"; $("inpCoincWin").value = "25"; $("selCoincDisc").value = "leading-edge";
      if ($("inpCoincDetX")) $("inpCoincDetX").value = "200";
      if ($("inpCoincDetY")) $("inpCoincDetY").value = "200";
      if ($("inpCoincThick")) $("inpCoincThick").value = "10";
      if ($("inpCoincBgHz")) $("inpCoincBgHz").value = "250";
      if ($("selCoincSensor")) $("selCoincSensor").value = "hamamatsu.r9880u_110";
    } else if (e.target.value === "pet-511") {
      $("inpCoincSep").value = "200"; $("inpCoincWin").value = "3"; $("selCoincDisc").value = "cfd";
      if ($("inpCoincDetX")) $("inpCoincDetX").value = "3";
      if ($("inpCoincDetY")) $("inpCoincDetY").value = "3";
      if ($("inpCoincThick")) $("inpCoincThick").value = "20";
      if ($("selCoincPlanes")) $("selCoincPlanes").value = "2";
      if ($("inpCoincBgHz")) $("inpCoincBgHz").value = "5000";
      if ($("selCoincSensor")) $("selCoincSensor").value = "hamamatsu.s14160_3050hs";
    } else {
      $("inpCoincSep").value = "300"; $("inpCoincWin").value = "20"; $("selCoincDisc").value = "leading-edge";
      if ($("inpCoincDetX")) $("inpCoincDetX").value = "100";
      if ($("inpCoincDetY")) $("inpCoincDetY").value = "100";
      if ($("inpCoincThick")) $("inpCoincThick").value = "10";
      if ($("inpCoincBgHz")) $("inpCoincBgHz").value = "250";
      if ($("selCoincSensor")) $("selCoincSensor").value = "hamamatsu.r9880u_110";
    }
    syncCoincModeVisibility();
  });
  $("inpFieldUpload").addEventListener("change", async (e) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const content = await file.text();
    await runFieldSim(false, {
      filename: file.name,
      content,
      edep_kev: Number($("inpFieldEdep").value) || 59.5,
      depth_um: Number($("inpFieldDepth").value) || 150,
      material: $("selFieldMat").value,
      rf_ohm: Number($("inpFieldRf").value) || 100000,
      spice: $("selFieldSpice").value,
    });
  });
}


function downloadBlob(filename, content, mime = "text/plain;charset=utf-8") {
  const blob = new Blob([content], { type: mime });
  const a = document.createElement("a");
  a.href = URL.createObjectURL(blob); a.download = filename; a.click(); URL.revokeObjectURL(a.href);
}
function exportCanvasPng(canvasId, filename) {
  const c = $(canvasId);
  if (!c) return;
  const wasOn = showPlotWatermarks;
  if (wasOn) {
    suppressWatermarkForExport = true;
    drawAllPlots();
  }
  const a = document.createElement("a");
  a.href = c.toDataURL("image/png");
  a.download = filename;
  a.click();
  if (wasOn) {
    suppressWatermarkForExport = false;
    drawAllPlots();
  }
}
function uqSourceColor(srcKey) {
  if (srcKey === "datasheet") return "#38bdf8";
  if (srcKey === "user") return "#10b981";
  if (srcKey === "statistical") return "#ec4899";
  return "#f59e0b";
}

function uqSourceClass(srcKey) {
  if (srcKey === "datasheet") return "uq-src-datasheet";
  if (srcKey === "user") return "uq-src-user";
  if (srcKey === "statistical") return "uq-src-stat";
  return "uq-src-assumption";
}

function uqFormatParamName(name) {
  if (name === "istatistik" || name === "statistical") return t("uqStatLabel");
  if (name === "yok" || name === "none") return t("uqNoneLabel");
  const key = `uqP_${name}`;
  const translated = t(key);
  return translated !== key ? translated : name;
}

function uqSourceLabel(item) {
  if (item.isStat) return t("uqSrcStat");
  const base = currentLang === "tr"
    ? (item.source_label_tr || t("uqSrcAssumption"))
    : (item.source_label_en || t("uqSrcAssumption"));
  return item.source_was_assumed ? `${base} (${t("uqAutoTag")})` : base;
}

function uqBudgetContributorsSorted(b) {
  if (!b) return [];
  const optNum = (v) => strictFiniteNumber(v);
  const items = [];
  const statSig = strictFiniteNumber(b.statistical?.sigma);
  const statShare = strictFiniteNumber(b.statistical?.share_of_total_pct);
  if (b.statistical && ((statSig != null && statSig > 0) || (statShare != null && statShare > 0))) {
    items.push({
      isStat: true,
      rank: null,
      name: "statistical",
      displayName: t("uqStatLabel"),
      sourceKey: "statistical",
      source_label_tr: I18N.tr.uqSrcStat,
      source_label_en: I18N.en.uqSrcStat,
      source_was_assumed: false,
      sobol_first: null,
      sobol_total: null,
      sigma: optNum(b.statistical.sigma),
      share_of_total_pct: optNum(b.statistical.share_of_total_pct),
      input_sigma: null,
      unit: b.unit || "",
      note: b.statistical.note || "",
    });
  }
  for (const p of (b.parameters || [])) {
    items.push({
      isStat: false,
      rank: p.rank,
      name: p.name,
      displayName: uqFormatParamName(p.name),
      sourceKey: p.source || "assumption",
      source_label_tr: p.source_label_tr,
      source_label_en: p.source_label_en,
      source_was_assumed: Boolean(p.source_was_assumed),
      sobol_first: optNum(p.sobol_first),
      sobol_total: optNum(p.sobol_total),
      sigma: optNum(p.sigma),
      share_of_total_pct: optNum(p.share_of_total_pct),
      input_sigma: optNum(p.input_sigma),
      nominal: optNum(p.nominal),
      paramUnit: p.unit || "",
      unit: b.unit || "",
    });
  }
  items.sort((a, b2) => (Number(b2.share_of_total_pct) || 0) - (Number(a.share_of_total_pct) || 0));
  return items;
}

function renderResolutionBudget() {
  const host = $("resBudgetBar");
  const uqBox = $("mcaUqBudgetBox");
  if (!host || !lastBudget) {
    if (host) host.innerHTML = "";
    if (uqBox) uqBox.classList.add("hidden");
    return;
  }
  const b = lastBudget;
  const pctW = (v) => {
    const n = strictFiniteNumber(v);
    return n != null && n > 0 ? Math.min(100, n).toFixed(1) : "0.0";
  };
  const nPeNum = strictFiniteNumber(b.estimated_n_pe);
  const nPeTxt = nPeNum != null ? Math.round(nPeNum).toLocaleString() : "—";
  host.innerHTML = `
    <div style="display:flex;justify-content:space-between;gap:8px;flex-wrap:wrap;">
      <strong>${t("budgetTitle")} · N_pe ≈ ${nPeTxt}</strong>
      <span class="muted">${escapeHtml(b.dominant_source || "")}</span>
    </div>
    <div class="budget-bar">
      <div class="budget-seg-stat" style="width:${pctW(b.share_stat_pct)}%"></div>
      <div class="budget-seg-enf" style="width:${pctW(b.share_enf_pct)}%"></div>
      <div class="budget-seg-elec" style="width:${pctW(b.share_elec_pct)}%"></div>
      <div class="budget-seg-intr" style="width:${pctW(b.share_intrinsic_pct)}%"></div>
    </div>
    <div class="budget-legend">
      <span style="color:var(--info-link);">■ Stat: ${uqFx(b.r_stat_pct, 2)}% (${uqFx(b.share_stat_pct, 0)}%)</span>
      <span style="color:var(--warn-accent);">■ ENF: ${uqFx(b.r_enf_pct, 2)}% (${uqFx(b.share_enf_pct, 0)}%)</span>
      <span style="color:var(--bad-accent);">■ Elec: ${uqFx(b.r_elec_pct, 3)}% (${uqFx(b.share_elec_pct, 1)}%)</span>
      <span style="color:var(--purple-budget);">■ Intr/Geom: ${uqFx(b.r_intrinsic_pct, 2)}% (${uqFx(b.share_intrinsic_pct, 0)}%)</span>
    </div>
    <div class="muted" style="margin-top:3px;">${escapeHtml(b.recommendation || "")}</div>`;

  const uq = b.uncertainty_budget;
  if (!uqBox) return;
  if (!uq) {
    uqBox.classList.add("hidden");
    return;
  }
  uqBox.classList.remove("hidden");
  const unit = uq.unit || "%";
  const headEl = $("mcaUqHeadline");
  if (headEl) {
    headEl.textContent = `FWHM = ${uqFx(uq.nominal, 2)} ± ${uqFx(uq.total_sigma, 2)} ${unit}`;
  }
  const items = uqBudgetContributorsSorted(uq);
  const barEl = $("mcaUqBar");
  if (barEl) {
    barEl.innerHTML = items
      .filter((it) => Number(it.share_of_total_pct) > 0.2)
      .map((it) => `<div style="width:${pctW(it.share_of_total_pct)}%; background:${uqSourceColor(it.sourceKey)};" title="${escapeHtml(`${it.displayName}: ${uqFx(it.share_of_total_pct, 1)}% (${uqSourceLabel(it)})`)}"></div>`)
      .join("");
  }
  const legEl = $("mcaUqLegend");
  if (legEl) {
    legEl.innerHTML = items
      .map((it) => {
        const col = uqSourceColor(it.sourceKey);
        const cls = uqSourceClass(it.sourceKey);
        const srcTxt = uqSourceLabel(it);
        return `<span class="uq-chip"><span class="uq-dot" style="background:${col};"></span><span>${escapeHtml(it.displayName)}: ${uqFx(it.share_of_total_pct, 1)}%</span><span class="uq-src-badge ${cls}">${escapeHtml(srcTxt)}</span></span>`;
      })
      .join("");
  }
  const noteEl = $("mcaUqNote");
  if (noteEl) {
    const ci95 = Array.isArray(uq.ci95) ? uq.ci95 : [null, null];
    noteEl.textContent = tf("uqMcaNoteFmt", {
      lo: uqFx(ci95[0], 2),
      hi: uqFx(ci95[1], 2),
      dom: uqFormatParamName(uq.dominant_contributor),
      assumed: uq.assumption_count ?? 0,
      unspec: uq.unspecified_source_count ?? 0,
    });
  }
}

async function updateResolutionBudget(force = false) {
  const host = $("resBudgetBar");
  if (!host || !lastRun?.report?.analysis?.mca?.fit) {
    if (host) host.innerHTML = "";
    if ($("mcaUqBudgetBox")) $("mcaUqBudgetBox").classList.add("hidden");
    lastBudget = null;
    lastBudgetRunKey = null;
    return;
  }
  const a = lastRun.report.analysis, fit = a.mca.fit;
  const sObj = (appState?.catalog || []).find((c) => c.id === project?.sensor?.component_id);
  const gain = strictFiniteNumber(sObj?.parameters?.gain);
  if (gain == null || gain <= 0) {
    if (host) host.innerHTML = "";
    if ($("mcaUqBudgetBox")) $("mcaUqBudgetBox").classList.add("hidden");
    lastBudget = null;
    lastBudgetRunKey = null;
    return;
  }
  const enf = sObj?.category === "pmt" ? 1.25 : 1.18;
  const runKey = `${fit.resolution_pct}|${fit.mean_mv}|${a.baseline_noise_rms_mv}|${a.mean_charge_pc}|${gain}|${enf}|${a.mca.total_counts}`;
  if (!force && lastBudget && lastBudgetRunKey === runKey) {
    renderResolutionBudget();
    return;
  }
  const peakSig = Number.isFinite(fit.mean_std_err_mv) && fit.mean_std_err_mv > 0
    ? fit.mean_std_err_mv
    : Math.max(0.05, Math.abs(fit.mean_mv) * 0.01);
  const qVal = strictFiniteNumber(a.mean_charge_pc);
  const nzVal = strictFiniteNumber(a.baseline_noise_rms_mv);
  const paramUqs = [
    { name: "sensor_gain", unit: "", nominal: gain, sigma: Math.max(1.0, Math.abs(gain) * 0.10), source: "datasheet" },
    { name: "excess_noise_factor", unit: "", nominal: enf, sigma: 0.04 },
    { name: "photopeak_mv", unit: "mV", nominal: Math.max(0.1, fit.mean_mv), sigma: peakSig, source: "user" },
  ];
  if (qVal != null) {
    paramUqs.push({ name: "mean_charge_pc", unit: "pC", nominal: Math.max(0.01, qVal), sigma: Math.max(0.005, Math.abs(qVal) * 0.03), source: "user" });
  }
  if (nzVal != null) {
    paramUqs.push({ name: "baseline_noise_rms_mv", unit: "mV", nominal: Math.max(0.0, nzVal), sigma: Math.max(0.001, Math.abs(nzVal) * 0.10), source: "user" });
  }
  const reqBody = {
    total_resolution_pct: fit.resolution_pct,
    photopeak_mv: fit.mean_mv,
    baseline_noise_rms_mv: a.baseline_noise_rms_mv,
    mean_charge_pc: a.mean_charge_pc,
    sensor_gain: gain,
    excess_noise_factor: enf,
    n_samples: 1024,
    sampling: "sobol",
    parameter_uncertainties: paramUqs,
  };
  if (Number.isFinite(a.mca.total_counts) && a.mca.total_counts >= 1) {
    reqBody.statistical_counts = Math.round(a.mca.total_counts);
  }
  try {
    const res = await fetch("/api/resolution-budget", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(reqBody),
    });
    if (!res.ok) return;
    lastBudget = await res.json();
    lastBudgetRunKey = runKey;
    renderResolutionBudget();
  } catch (_) {}
}
async function runExpCompare(expText, label) {
  if (!lastRun?.report?.analysis?.mca) return;
  const mca = lastRun.report.analysis.mca;
  try {
    const res = await fetch("/api/exp-compare", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ sim_x: mca.bin_centers_mv, sim_counts: mca.counts, exp_text: expText, label }),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || "Exp compare failed");
    lastExpCompare = data;
    $("btnExpClear").classList.remove("hidden");
    $("expFitBar").textContent = `✓ ${data.summary}`;
    drawMcaPlot();
    setAdvisory(`✓ ${data.summary}`);
  } catch (err) { setAdvisory(`${tf("errOf", { what: t("lblExpOverlay") })}: ${err.message}`, "err-text"); }
}
function runDemoLabOverlay() {
  if (!lastRun?.report?.analysis?.mca) return;
  const mca = lastRun.report.analysis.mca;
  const lines = ["# Demo Lab MCA (mV, counts)"];
  for (let i = 0; i < mca.bin_centers_mv.length; i++) {
    const mean = Math.max(0, mca.counts[i] * 2.4 + 2.0);
    const val = Math.max(0, Math.round(mean + (Math.random() - 0.5) * 2.0 * Math.sqrt(mean + 1)));
    lines.push(`${(mca.bin_centers_mv[i] * 1.006).toFixed(2)},${val}`);
  }
  runExpCompare(lines.join("\n"), "Lab Benchmark (Demo)");
}
function buildLatexPayload() {
  if (!project || !lastRun?.report) return null;
  const rep = lastRun.report, a = rep.analysis, fit = a.mca.fit;
  return {
    project_name: project.name, resolved_lod: rep.resolved_lod,
    transport_backend: rep.transport_backend, electronics_backend: rep.electronics_backend,
    parameters: Object.entries(project.parameters || {}).map(([name, d]) => ({ name, expr: String(d.expr), unit: String(d.unit || "") })),
    stages: rep.stages, detected_fraction_pct: a.detected_fraction_pct,
    effective_pde_pct: a.effective_qe_or_pde * 100.0, mean_charge_pc: a.mean_charge_pc,
    baseline_noise_rms_mv: a.baseline_noise_rms_mv, photopeak_mv: fit?.mean_mv ?? null,
    photopeak_err_mv: fit?.mean_std_err_mv ?? null, fwhm_mv: fit?.fwhm_mv ?? null,
    resolution_pct: fit?.resolution_pct ?? null, r_squared: fit?.r_squared ?? null,
    mca_x_mv: a.mca.bin_centers_mv, mca_counts: a.mca.counts, mca_fit: a.mca.fit_curve || [],
    budget: lastBudget ? { estimated_n_pe: lastBudget.estimated_n_pe, r_stat_pct: lastBudget.r_stat_pct, r_enf_pct: lastBudget.r_enf_pct, r_elec_pct: lastBudget.r_elec_pct, r_intrinsic_pct: lastBudget.r_intrinsic_pct, dominant_source: lastBudget.dominant_source } : null,
    exp_summary: lastExpCompare?.summary ?? null,
    coinc_summary: lastCoinc ? `Mode: ${lastCoinc.mode}, True/Acc: ${lastCoinc.true_coincidences}/${lastCoinc.accidental_coincidences}, R_acc=${lastCoinc.analytic_random_rate_hz.toFixed(4)} Hz${lastCoinc.tof_fit ? `, dt=${lastCoinc.tof_fit.mean_dt_ns.toFixed(3)} ns, CTR=${lastCoinc.tof_fit.fwhm_ps.toFixed(1)} ps FWHM` : ""}.` : null,
    field_summary: lastField ? `COMSOL ${lastField.grid_dims.join("x")} (${lastField.material_name}), Shockley-Ramo Q=${lastField.ramo.integrated_charge_fc.toFixed(4)} fC (err ${lastField.ramo.ramo_relative_error_pct.toFixed(4)}%).` : null,
  };
}
async function exportAcademicLatex() {
  const payload = buildLatexPayload();
  if (!payload) { setAdvisory(t("msgRunBeforeLatex"), "warn-text"); return; }
  try {
    const res = await fetch("/api/export-latex", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || "LaTeX export failed");
    downloadBlob(data.filename, data.tex_content, "application/x-tex;charset=utf-8");
    setAdvisory(`✓ ${tf("msgExportedLatex", { file: data.filename })}`);
  } catch (err) { setAdvisory(`${tf("errOf", { what: t("lblLaTeX") })}: ${err.message}`, "err-text"); }
}
async function exportReproducibleBundle() {
  if (!project) { setAdvisory(currentLang === "tr" ? "Aktif proje yüklü değil." : "No active project loaded.", "warn-text"); return; }
  try {
    const res = await fetch("/api/export-bundle", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        project_name: project.name || "detforge_experiment",
        project_json: JSON.stringify(project, null, 2) + "\n",
        latex_request: buildLatexPayload(),
        hardware_summary: lastHwBridge?.summary ?? null,
      }),
    });
    if (!res.ok) {
      const err = await res.json().catch(() => ({ error: "Bundle export failed" }));
      throw new Error(err.error || "Bundle export failed");
    }
    const blob = await res.blob();
    const slug = (project.name || "detforge_experiment").toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "") || "detforge_experiment";
    const fname = `${slug}.dfbundle.zip`;
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = fname;
    a.click();
    URL.revokeObjectURL(url);
    setAdvisory(currentLang === "tr"
      ? `✓ Tekrarlanabilir Deney Paketi indirildi: ${fname} (proje JSON, EC kalibrasyon, LaTeX, CITATION.cff, SHA-256 manifest)`
      : `✓ Downloaded Reproducible Experiment Bundle: ${fname} (project JSON, EC calibration, LaTeX, CITATION.cff, SHA-256 manifest)`);
  } catch (err) {
    setAdvisory(`${tf("errOf", { what: t("lblBundle") })}: ${err.message}`, "err-text");
  }
}
async function exportCoincVcd() {
  if (!lastCoinc?.scatter_sample?.length) { setAdvisory(t("msgRunCoincFirst"), "warn-text"); return; }
  try {
    const res = await fetch("/api/coinc-vcd", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode: lastCoinc.mode, threshold_mv: 25.0, pulse_width_ns: 15.0, scatter_sample: lastCoinc.scatter_sample }),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || "VCD failed");
    downloadBlob(data.filename, data.vcd_content);
    setAdvisory(`✓ ${tf("msgExportedVcd", { file: data.filename, n: data.event_count })}`);
  } catch (err) { setAdvisory(`${tf("errOf", { what: t("lblVCD") })}: ${err.message}`, "err-text"); }
}
function attachHoverTooltip(canvasId, formatter) {
  const c = $(canvasId), tip = $("plotTooltip");
  if (!c || !tip) return;
  c.addEventListener("mousemove", (e) => {
    const r = c.getBoundingClientRect();
    const msg = formatter(e.clientX - r.left, e.clientY - r.top, r.width, r.height);
    if (!msg) { tip.classList.add("hidden"); return; }
    tip.textContent = msg; tip.classList.remove("hidden");
    tip.style.left = `${Math.min(window.innerWidth - 190, e.clientX + 14)}px`;
    tip.style.top = `${Math.max(10, e.clientY - 12)}px`;
  });
  c.addEventListener("mouseleave", () => tip.classList.add("hidden"));
}


function drawChainPlots() {
  if (!lastChain) return;
  const cW = $("canvasChainWave");
  if (cW && lastChain.t_ns?.length >= 2) {
    const { ctx, w, h } = prepCanvas(cW);
    const pad = { left: 54, right: 44, top: 20, bottom: 26 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    drawGrid(ctx, pad, plotW, plotH);

    const ts = lastChain.t_ns;
    const tMax = Math.max(1, ts[ts.length - 1]);
    const aMax = Math.max(200, lastChain.threshold_mv * 1.5, ...lastChain.v_amp1_mv, ...lastChain.v_amp2_mv) * 1.12;
    const vcc = Math.max(1.0, lastChain.vcc_v);

    // Threshold dashed line
    const yTh = pad.top + plotH - (lastChain.threshold_mv / aMax) * plotH;
    ctx.save(); ctx.setLineDash([5, 4]); ctx.strokeStyle = "rgba(239,68,68,0.8)";
    ctx.beginPath(); ctx.moveTo(pad.left, yTh); ctx.lineTo(pad.left + plotW, yTh); ctx.stroke(); ctx.restore();

    const trace = (arr, maxV, col, lw, dash = []) => {
      ctx.save(); ctx.strokeStyle = col; ctx.lineWidth = lw; ctx.setLineDash(dash); ctx.beginPath();
      ts.forEach((tv, i) => {
        const x = pad.left + (tv / tMax) * plotW;
        const y = pad.top + plotH - (Math.max(0, arr[i]) / maxV) * plotH;
        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      });
      ctx.stroke(); ctx.restore();
    };
    trace(lastChain.v_comp1_v, vcc * 1.12, "rgba(74,222,128,0.85)", 1.5, [4, 2]);
    trace(lastChain.v_comp2_v, vcc * 1.12, "rgba(52,211,153,0.65)", 1.3, [2, 2]);
    trace(lastChain.v_coinc_v, vcc * 1.12, "#ec4899", 2.3);
    trace(lastChain.v_amp1_mv, aMax, "#38bdf8", 2.0);
    trace(lastChain.v_amp2_mv, aMax, "#f59e0b", 1.8);

    ctx.font = "11px monospace";
    for (let i = 0; i <= 4; i++) {
      const y = pad.top + (plotH * i) / 4 + 4;
      ctx.fillStyle = "#7dd3fc"; ctx.fillText(`${((aMax * (4 - i)) / 4).toFixed(0)} mV`, 4, y);
      ctx.fillStyle = "#f472b6"; ctx.fillText(`${((vcc * 1.12 * (4 - i)) / 4).toFixed(1)} V`, w - 38, y);
    }
    ctx.fillStyle = "#94a3b8";
    drawNiceXAxis(ctx, pad, plotW, plotH, 0, tMax, "ns", 6);
    drawWatermark(ctx, w, h);
  }

  const cTw = $("canvasChainWalk");
  const pts = (lastChain.timewalk_points || []).filter((p) => p.walk_ps != null);
  if (cTw && pts.length >= 2) {
    const { ctx, w, h } = prepCanvas(cTw);
    const pad = { left: 54, right: 50, top: 20, bottom: 26 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    drawGrid(ctx, pad, plotW, plotH);

    const xs = pts.map((p) => p.peak_mv);
    const xMin = Math.min(...xs), xMax = Math.max(...xs);
    const xSpan = Math.max(1, xMax - xMin);
    const walks = pts.map((p) => p.walk_ps);
    const jits = pts.map((p) => p.elec_jitter_ps);
    const wMin = Math.min(0, ...walks), wMax = Math.max(20, ...walks) * 1.15;
    const jMax = Math.max(5, ...jits) * 1.25;

    const plotLine = (ys, yLo, yHi, col) => {
      ctx.strokeStyle = col; ctx.fillStyle = col; ctx.lineWidth = 2.1; ctx.beginPath();
      pts.forEach((p, i) => {
        const x = pad.left + ((p.peak_mv - xMin) / xSpan) * plotW;
        const y = pad.top + plotH - ((ys[i] - yLo) / Math.max(1e-6, yHi - yLo)) * plotH;
        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      });
      ctx.stroke();
      pts.forEach((p, i) => {
        const x = pad.left + ((p.peak_mv - xMin) / xSpan) * plotW;
        const y = pad.top + plotH - ((ys[i] - yLo) / Math.max(1e-6, yHi - yLo)) * plotH;
        ctx.beginPath(); ctx.arc(x, y, 3.8, 0, Math.PI * 2); ctx.fill();
      });
    };
    plotLine(walks, wMin, wMax, "#38bdf8");
    plotLine(jits, 0, jMax, "#f59e0b");

    ctx.font = "11px monospace";
    for (let i = 0; i <= 4; i++) {
      const y = pad.top + (plotH * i) / 4 + 4;
      ctx.fillStyle = "#7dd3fc"; ctx.fillText(`${(wMin + ((wMax - wMin) * (4 - i)) / 4).toFixed(0)} ps`, 4, y);
      ctx.fillStyle = "#fbbf24"; ctx.fillText(`${((jMax * (4 - i)) / 4).toFixed(1)} ps`, w - 46, y);
    }
    ctx.fillStyle = "#94a3b8";
    pts.forEach((p) => ctx.fillText(`${p.peak_mv.toFixed(0)} mV`, pad.left + ((p.peak_mv - xMin) / xSpan) * plotW - 18, h - 7));
    drawWatermark(ctx, w, h);
  }
}

async function runSpiceChainStudy() {
  const btn = $("btnRunChain");
  btn.disabled = true;
  btn.textContent = t("btnSolving");
  const isLatest = claimRun("chain");
  try {
    const res = await fetch("/api/spice-chain", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        sensor_model: $("selChainSensor").value,
        engine: $("selChainEng").value,
        charge_ch1_pc: Number($("inpChainQ1").value) || 250,
        charge_ch2_pc: Number($("inpChainQ2").value) || 220,
        delta_t_ns: Number($("inpChainDt").value) || 2.0,
        rf_ohm: Number($("inpChainRf").value) || 150,
        threshold_mv: Number($("inpChainVth").value) || 150,
        run_timewalk: true,
      }),
    });
    const data = await res.json();
    if (!isLatest()) return;
    if (!res.ok) throw new Error(data.error || "SPICE chain run failed");
    lastChain = data;
    $("chainMetrics").innerHTML = `
      <div class="metric-card"><span>Ch1 / Ch2 Peak &amp; ToT</span><strong>${data.ch1.peak_mv.toFixed(0)} / ${data.ch2.peak_mv.toFixed(0)} mV</strong><small>ToT: ${data.ch1.tot_ns.toFixed(1)} / ${data.ch2.tot_ns.toFixed(1)} ns · t_pd: ${(data.ch1.prop_delay_ns ?? 0).toFixed(2)} ns</small></div>
      <div class="metric-card"><span>Hardware AND (SN74LVC1G08)</span><strong>${data.coinc_fired ? "FIRED" : "NO COINC"} (${data.coinc_width_ns.toFixed(1)} ns)</strong><small>Meas Δt: ${data.measured_dt_ns != null ? data.measured_dt_ns.toFixed(3) + " ns" : "—"} · AND t_pd: ${(data.and_prop_delay_ns ?? 0).toFixed(2)} ns</small></div>
      <div class="metric-card"><span>Hardware Time-Walk</span><strong>${data.timewalk_span_ps != null ? data.timewalk_span_ps.toFixed(1) + " ps" : "—"}</strong><small>0.4x..2.5x Q₁ · ${data.comparator_model_used}</small></div>
      <div class="metric-card"><span>Slew &amp; Electronic Jitter</span><strong>σ_t = ${data.ch1.elec_jitter_ps.toFixed(1)} ps</strong><small>dV/dt = ${data.ch1.slew_mv_per_ns.toFixed(1)} mV/ns · ${data.engine_used}</small></div>`;
    $("chainDeckPre").textContent = data.spice_deck || "";
    drawChainPlots();
    setAdvisory(`✓ ${data.notes.join(" · ")}`);
  } catch (err) {
    if (!isLatest()) return;
    setAdvisory(`${tf("errOf", { what: t("lblSPICEChain") })}: ${err.message}`, "err-text");
  } finally {
    btn.disabled = false;
    btn.textContent = t("btnRunChain");
  }
}


function renderEngineMatrix() {
  const host = $("engineMatrix");
  if (!host || !lastEngines?.engines) return;
  host.innerHTML = lastEngines.engines
    .map((e) => `
      <div class="engine-card ${e.available ? "ready" : ""}">
        <div class="engine-head">
          <strong>${e.name}</strong>
          <span class="eng-pill ${e.available ? "on" : "off"}">${e.available ? "READY" : (e.optional ? (currentLang === "tr" ? "Yok · İsteğe bağlı" : "Optional") : "OFF")}</span>
        </div>
        <div class="muted" style="font-family:monospace; margin-bottom:3px;">${e.version}</div>
        <div class="muted" style="line-height:1.35;">${e.capabilities.slice(0, 3).join(" · ")}</div>
      </div>`)
    .join("");

  const readyShort = lastEngines.engines
    .filter((e) => e.available)
    .map((e) => (e.id === "geant4" ? `G4 ${e.version}` : e.id === "ltspice" ? "LTspice" : e.id === "comsol" ? "COMSOL 6.1" : e.id === "root" ? `ROOT ${e.version}` : e.id));
  if (readyShort.length && appState?.hardware) {
    $("hwPill").textContent = `${appState.hardware.cpu_logical_cores}C · ${readyShort.join(" · ")}`;
  }
}

async function loadEnginesSuite() {
  try {
    const res = await fetch("/api/engines");
    if (!res.ok) return;
    lastEngines = await res.json();
    if (lastEngines?.studio_version) {
    const v = `v${lastEngines.studio_version}`;
    if ($("versionBadge")) $("versionBadge").textContent = v;
    if ($("aboutVersion")) $("aboutVersion").textContent = v;
  }
  renderEngineMatrix();
  renderEnginesPopover();
  } catch (_) {}
}

function drawSemiMcaPlots() {
  if (!lastSemiMca) return;
  const cCce = $("canvasSemiCce");
  if (cCce && lastSemiMca.cce_z_um?.length >= 2) {
    const { ctx, w, h } = prepCanvas(cCce);
    const pad = { left: 48, right: 34, top: 22, bottom: 28 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const zs = lastSemiMca.cce_z_um;
    const zMax = Math.max(1, zs[zs.length - 1]);
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, 100, "CCE (%)", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, 0, zMax, "µm", 6);
    const trace = (arr, col, lw, dash = []) => {
      ctx.save(); ctx.strokeStyle = col; ctx.lineWidth = lw; ctx.setLineDash(dash); ctx.beginPath();
      zs.forEach((z, i) => {
        const x = pad.left + (z / zMax) * plotW;
        const pct = Math.min(100, Math.max(0, arr[i] * 100));
        const y = pad.top + plotH - (pct / 100) * plotH;
        if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
      });
      ctx.stroke(); ctx.restore();
    };
    trace(lastSemiMca.cce_electron, "#38bdf8", 1.5, [4, 3]);
    trace(lastSemiMca.cce_hole, "#f59e0b", 1.5, [4, 3]);
    if ($("chkShowRamoPhi")?.checked && lastSemiMca.ramo_phi_w?.length) {
      trace(lastSemiMca.ramo_phi_w, "rgba(148,163,184,0.65)", 1.3, [2, 3]);
    }
    if (lastSemiMca.cce_hecht_analytic?.length) {
      trace(lastSemiMca.cce_hecht_analytic, "#ec4899", 2.0, [6, 3]);
    }
    trace(lastSemiMca.cce_total, "#10b981", 2.3);
    drawWatermark(ctx, w, h);
  }

  const cMca = $("canvasSemiMca");
  if (cMca && lastSemiMca.mca_counts?.length) {
    const { ctx, w, h } = prepCanvas(cMca);
    const pad = { left: 52, right: 34, top: 22, bottom: 28 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const cnts = lastSemiMca.mca_counts, es = lastSemiMca.mca_energy_kev;
    const n = cnts.length;
    const rawMax = Math.max(1, ...cnts);
    const yScale = niceScale(0, rawMax * 1.05, 5);
    const yMax = Math.max(1, yScale.niceMax);
    const eMin = es[0], eMax = es[n - 1];
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, "Counts", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, eMin, eMax, "keV", 6);
    const barW = plotW / n;
    ctx.fillStyle = "rgba(56, 189, 248, 0.62)";
    for (let i = 0; i < n; i++) {
      const bh = (cnts[i] / yMax) * plotH;
      ctx.fillRect(pad.left + i * barW + 0.5, pad.top + plotH - bh, Math.max(1, barW - 1), bh);
    }
    drawWatermark(ctx, w, h);
  }
}

async function runSemiMcaStudy() {
  const btn = $("btnRunSemiMca");
  btn.disabled = true; btn.textContent = t("btnSolving");
  try {
    const te = parseFloat($("inpSemiTe").value);
    const th = parseFloat($("inpSemiTh").value);
    const res = await fetch("/api/semi-mca", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        field_path: $("selSemiField").value || $("selFieldFile").value,
        material: $("selSemiMat").value,
        energy_kev: Number($("inpSemiE").value) || 59.5,
        events: 8000,
        tau_e_us: Number.isFinite(te) && te > 0 ? te : null,
        tau_h_us: Number.isFinite(th) && th > 0 ? th : null,
        enc_electrons: Number($("inpSemiEnc").value) || 120,
        bins: 64,
        allow_mismatch: Boolean($("chkSemiOverride")?.checked),
      }),
    });
    const d = await res.json();
    const vb = $("semiValBanner");
    if (!res.ok) {
      if (vb) { vb.classList.remove("hidden"); vb.style.background = "var(--bad-bg)"; vb.style.color = "var(--bad-fg)"; vb.textContent = `⚠ ${d.error || "Field validation failed"}`; }
      throw new Error(d.error || "3D Semi MCA failed");
    }
    lastSemiMca = d;
    if (vb) {
      if (d.validation_issues?.length) {
        vb.classList.remove("hidden");
        vb.style.background = "var(--warn-bg)"; vb.style.color = "var(--warn-fg)";
        vb.textContent = d.validation_issues.map((x) => `[${x.severity.toUpperCase()} · ${x.field_path}] ${x.message}`).join(" | ");
      } else {
        vb.classList.add("hidden");
      }
    }
    $("semiMetrics").innerHTML = `
      <div class="metric-card"><span>${currentLang === "tr" ? "Ortalama CCE (Hecht)" : "Mean CCE (Hecht)"}</span><strong>${d.mean_cce_pct.toFixed(2)}%</strong><small>${d.material_name} · ${d.thickness_um.toFixed(0)} µm</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Fotopik & FWHM" : "Photopeak & FWHM"}</span><strong>${d.peak_energy_kev.toFixed(2)} keV</strong><small>FWHM = ${d.fwhm_kev.toFixed(2)} keV (R = ${d.resolution_pct.toFixed(2)}%)</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Boşluk Kuyruğu & λ/L" : "Hole-Tailing & Drift λ/L"}</span><strong>${d.tail_fraction_pct.toFixed(1)}%</strong><small>λ_e/L = ${d.lambda_e_over_l.toFixed(2)} · λ_h/L = ${d.lambda_h_over_l.toFixed(2)} (E=${d.mean_ez_v_cm.toFixed(0)} V/cm)</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Simüle Olay" : "Simulated Events"}</span><strong>${d.events.toLocaleString()}</strong><small>${d.field_source}</small></div>`;
    drawSemiMcaPlots();
    setAdvisory(`✓ ${d.summary}`);
  } catch (err) { setAdvisory(`${tf("errOf", { what: t("lbl3DSemiMCA") })}: ${err.message}`, "err-text"); }
  finally { btn.disabled = false; btn.textContent = t("btnRunSemiMca"); }
}

async function runRootInspectStudy() {
  const btn = $("btnRunRoot");
  btn.disabled = true; btn.textContent = t("btnSolving");
  try {
    const rp = $("inpRootPath").value.trim();
    const res = await fetch("/api/root-inspect", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ root_path: rp || null }),
    });
    const d = await res.json();
    if (!res.ok) {
      const rawErr = String(d.error || "");
      if (rawErr.includes("step2_hits.root")) {
        $("rootSummaryBar").textContent = t("msgRootNoFile");
        setAdvisory(t("msgRootNoFile"), "warn-text");
        return;
      }
      throw new Error(rawErr || "CERN ROOT inspect failed");
    }
    lastRootInspect = d;
    const noteTag = d.monoenergetic_unbroadened ? " · <i>ham Geant4 E_dep</i>" : "";
    $("rootSummaryBar").innerHTML = `<b>${d.tree_name}</b> (${d.entries} entries · ${d.branches.join(", ")}) · Peak: <b>${d.fit_mean_kev.toFixed(2)} ± ${d.fit_sigma_kev.toFixed(2)} keV</b>${noteTag}`;
    const img = $("imgRootPlot");
    img.src = `/api/root-plot?ts=${Date.now()}`;
    img.classList.remove("hidden");
    setAdvisory(`✓ ${d.summary}`);
  } catch (err) {
    $("rootSummaryBar").textContent = `${t("errWord")}: ${err.message}`;
    setAdvisory(`${tf("errOf", { what: t("lblCERNROOT") })}: ${err.message}`, "err-text");
  } finally { btn.disabled = false; btn.textContent = t("btnRunRoot"); }
}

async function runComsolBatchStudy() {
  const mph = $("inpMphPath").value.trim();
  if (!mph) { setAdvisory(t("msgEnterMph"), "warn-text"); return; }
  const btn = $("btnRunComsol");
  btn.disabled = true; btn.textContent = t("btnSolving");
  $("comsolLogPre").textContent = tf("msgComsolRunning", { mph });
  try {
    const res = await fetch("/api/comsol-batch", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        mph_path: mph,
        threads: Number($("inpComsolNp").value) || 8,
        study_tag: $("inpComsolStudy").value.trim() || null,
      }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "COMSOL batch failed");
    $("comsolLogPre").textContent = `[${d.success ? "OK" : "ERR"} · ${(d.elapsed_ms / 1000).toFixed(2)} s] Out: ${d.output_mph}\n\n${d.log_tail}`;
    setAdvisory(`✓ ${tf("msgComsolDone", { s: (d.elapsed_ms / 1000).toFixed(2) })}`);
  } catch (err) {
    $("comsolLogPre").textContent = `${t("errWord")}: ${err.message}`;
    setAdvisory(`${tf("errOf", { what: t("lblCOMSOLBatch") })}: ${err.message}`, "err-text");
  } finally { btn.disabled = false; btn.textContent = t("btnRunComsol"); }
}

async function init() {
  applyTheme(detectInitialTheme(), false);
  document.documentElement.lang = currentLang;
  $("btnLangTr")?.classList.toggle("active", currentLang === "tr");
  $("btnLangEn")?.classList.toggle("active", currentLang === "en");
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    el.innerHTML = t(el.getAttribute("data-i18n"));
  });
  document.querySelectorAll("[data-i18n-title]").forEach((el) => {
    el.title = t(el.getAttribute("data-i18n-title"));
  });
  setupViewportInteractions();
  $("btnRun").addEventListener("click", onRunButtonClick);
  $("btnExportProj").addEventListener("click", () => {
    const out = structuredClone(project);
    const blob = new Blob([JSON.stringify(out, null, 2) + "\n"], { type: "application/json" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = "detforge_model.dfproj.json";
    a.click();
    URL.revokeObjectURL(a.href);
  });

  const res = await fetch("/api/state");
  appState = await res.json();
  project = structuredClone(appState.default_project);

  populateProjectSelector("examples/lyso_sipm_tia.dfproj.json");
  loadGallery();
  $("btnGalleryRun")?.addEventListener("click", runGalleryEntry);
  $("btnAsstAsk")?.addEventListener("click", runAssistantAsk);
  $("btnAsstGuide")?.addEventListener("click", runAssistantGuide);
  $("btnAsstApply")?.addEventListener("click", applyAssistantRecommendation);
  if (appState?.studio_version) {
    const v = `v${appState.studio_version}`;
    if ($("versionBadge")) $("versionBadge").textContent = v;
    if ($("aboutVersion")) $("aboutVersion").textContent = v;
  }
  loadEnginesSuite();
  loadCalibDatasets();
  loadEvBenchmarks();
  loadValidationStatus();
  loadFlexRayPreset();
  populateUserCompareDatalists();
  applyUserCompareSetupPreset("active");
  loadUserCompareRuns();
  renderUqBudgetParamRows($("selUqBudgetObs")?.value || "energy_fwhm");
  if ($("txtLabScanCsv") && !$("txtLabScanCsv").value.trim()) {
    $("txtLabScanCsv").value = DEMO_HV_PLATEAU_CSV;
  }
  if ($("txtRadProfile") && !$("txtRadProfile").value.trim()) {
    resetRadProfile();
  }
  ["rngSliceZ", "rngSliceY", "rngSliceX"].forEach((id) => {
    $(id)?.addEventListener("input", () => drawVoxelPocaSlices());
  });
  $("btnTomoDemoEmbed")?.addEventListener("click", () => {
    if ($("selCoincMode")) $("selCoincMode").value = "muon-tomography";
    syncCoincModeVisibility();
    if ($("selTomoMat")) $("selTomoMat").value = "Concrete";
    if ($("inpTomoThick")) $("inpTomoThick").value = "100";
    if ($("selTomoObjMat")) $("selTomoObjMat").value = "Pb";
    if ($("inpTomoObjX")) $("inpTomoObjX").value = "25";
    if ($("inpTomoObjY")) $("inpTomoObjY").value = "0";
    if ($("inpTomoObjZ")) $("inpTomoObjZ").value = "10";
    if ($("inpTomoObjSize")) $("inpTomoObjSize").value = "60";
    if ($("inpCoincEvents")) $("inpCoincEvents").value = "12000";
    runCoincStudy();
  });
    $("btnCopyCitation")?.addEventListener("click", () => {
    const txt = $("aboutCitationText")?.textContent?.trim();
    if (!txt) return;
    navigator.clipboard?.writeText(txt).catch(() => {});
    setAdvisory(currentLang === "tr" ? "✓ Atıf metni panoya kopyalandı." : "✓ Citation copied to clipboard.");
  });
  $("selProject").addEventListener("change", async (e) => {
    try {
      const r = await fetch("/api/load-project", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: e.target.value }),
      });
      const d = await r.json();
      if (!r.ok) throw new Error(d.error || "Failed loading project");
      project = d.project;
      lastRun = null;
      await preloadProjectCadMeshes();
      populateSweepParams();
      syncDeadTimeUiFromProject();
      renderInspector();
      draw3D();
      setAdvisory(`✓ ${project.name}`);
      document.dispatchEvent(new CustomEvent("detforge:project", { detail: project }));
    } catch (err) {
      setAdvisory(`${t("errProjectLoad")}: ${err.message}`, "err-text");
    }
  });

  populateFieldSelector("");
  populateSweepParams();
  syncDeadTimeUiFromProject();
  populateCoincSensors();

  const hw = appState.hardware;
  const g4Tag = appState.has_g4_runner ? "Geant4:OK" : "Geant4:OFF";
  const spTag = appState.spice_engines.length ? `SPICE:${appState.spice_engines[0]}` : "SPICE:OFF";
  $("hwPill").textContent = `${hw.cpu_logical_cores}C · ${hw.ram_total_gb.toFixed(1)}GB · ${g4Tag} · ${spTag}`;

  await preloadProjectCadMeshes();
  applyLanguage(currentLang);
  setAdvisory(t("readyMsg"));
  await initSession();
  maybeAutoStartTour();

  const urlTab = _dfUrlParams.get("tab");
  const captureMode = _dfUrlParams.get("capture") === "1";
  const tabBtn = urlTab ? document.querySelector(`.tab[data-tab="${urlTab}"]`) : null;
  if (urlTab && tabBtn) {
    activateTab(urlTab);
  }

  const runTabsInCapture = ["3d", "spice", "mca", "history", "bench"];
  const needsInitRun =
    !captureMode ||
    !urlTab ||
    (runTabsInCapture.includes(urlTab) &&
      !(urlTab === "3d" && _dfUrlParams.get("cad") === "1"));
  if (needsInitRun) {
    $("selLod").value = "0";
    await runStudy();
    $("selLod").value = "auto";
  }

  if (tabBtn) {
    if (!captureMode) {
      tabBtn.click();
    } else {
      if (urlTab === "history") {
        await loadHistory();
      } else if (urlTab === "bench") {
        await loadBenchmarks();
      } else if (urlTab === "field") {
        await runFieldSim(true);
      } else if (urlTab === "coinc") {
        await runCoincStudy();
      } else if (urlTab === "chain") {
        await runSpiceChainStudy();
      } else if (urlTab === "suite") {
        await loadEnginesSuite();
        await runSemiMcaStudy();
      } else if (urlTab === "calib") {
        if (!$("txtCalibPoints")?.value?.trim()) loadFlexRayPreset();
        await runCalibFitUi();
      } else if (urlTab === "3d" && _dfUrlParams.get("cad") === "1") {
        $("featureTreePanel")?.classList.remove("hidden");
        if (window.dfCad3d?.rebuildFeatureTree) {
          await window.dfCad3d.rebuildFeatureTree(
            "examples/cad/scintillator_array_housing.dfcad_tree.json",
            { reset: true }
          );
        }
        draw3D();
      } else if (urlTab === "sweep") {
        await runSweepStudy();
      } else if (urlTab === "hw") {
        loadHwDemoPmt();
      } else if (urlTab === "fem") {
        const sel = $("selProject");
        const femEx = "examples/fem_sipm_heating.dfproj.json";
        if (sel && [...sel.options].some((o) => o.value === femEx)) {
          const loaded = new Promise((res) => {
            document.addEventListener("detforge:project", res, { once: true });
            setTimeout(res, 5000);
          });
          sel.value = femEx;
          sel.dispatchEvent(new Event("change"));
          await loaded;
          $("btnRunFem")?.click();
        }
      } else if (urlTab === "optics") {
        await runOpticsStudy();
      } else if (urlTab === "daq") {
        await runDaqStudy();
      } else if (urlTab === "optuq") {
        await runOptuq();
      } else if (urlTab === "imaging") {
        await runImagingStudy();
      } else if (urlTab === "radiation") {
        await runRadiationStudy();
      } else if (urlTab === "neutron") {
        await runNeutronStudy();
      } else if (urlTab === "spectro") {
        await runSpectroStudy();
      } else if (urlTab === "assistant") {
        if ($("asstQuery")) {
          $("asstQuery").value = currentLang === "tr"
            ? "SiPM satürasyonu ve bias_mismatch eşiği nedir?"
            : "What are the SiPM saturation and bias_mismatch thresholds?";
        }
        await runAssistantGuide();
        await runAssistantAsk();
      }
    }
  }
}

init().catch((err) => setAdvisory(`${t("msgInitFailed")}: ${err.message}`, "err-text"));

// === Work session: recent projects, autosave recovery, undo/redo ===
// Undo/redo is a snapshot command stack: every settled edit pushes a JSON snapshot.
const HISTORY_LIMIT = 100;
const AUTOSAVE_DELAY_MS = 1500;
const sess = { undo: [], redo: [], current: null, source: null, timer: null, autoTimer: null };

function sessSnap() {
  return project ? JSON.stringify(project) : null;
}

function sessUpdateButtons() {
  if ($("btnUndo")) $("btnUndo").disabled = sess.undo.length === 0;
  if ($("btnRedo")) $("btnRedo").disabled = sess.redo.length === 0;
}

/** Reset history to the current project (after load / new project). */
function sessReset() {
  sess.undo = [];
  sess.redo = [];
  sess.current = sessSnap();
  sessUpdateButtons();
}

/** Record a command if the project changed since the last snapshot. */
function sessCommit() {
  const snap = sessSnap();
  if (snap === null || snap === sess.current) return;
  if (sess.current !== null) sess.undo.push(sess.current);
  if (sess.undo.length > HISTORY_LIMIT) sess.undo.shift();
  sess.redo = [];
  sess.current = snap;
  sessUpdateButtons();
  sessScheduleAutosave();
}

function sessScheduleCommit() {
  clearTimeout(sess.timer);
  sess.timer = setTimeout(sessCommit, 400);
}

function sessScheduleAutosave() {
  clearTimeout(sess.autoTimer);
  sess.autoTimer = setTimeout(async () => {
    if (!project) return;
    try {
      await fetch("/api/autosave", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ project, source: sess.source }),
      });
    } catch (_) {
      /* autosave is best-effort */
    }
  }, AUTOSAVE_DELAY_MS);
}

async function sessRestore(snap) {
  project = JSON.parse(snap);
  sess.current = snap;
  await preloadProjectCadMeshes();
  populateSweepParams();
  syncDeadTimeUiFromProject();
  renderInspector();
  draw3D();
  sessUpdateButtons();
  sessScheduleAutosave();
}

async function sessUndo() {
  sessCommit(); // flush a pending edit first so it can be undone
  if (!sess.undo.length) return;
  sess.redo.push(sess.current);
  await sessRestore(sess.undo.pop());
}

async function sessRedo() {
  if (!sess.redo.length) return;
  sess.undo.push(sess.current);
  await sessRestore(sess.redo.pop());
}

async function sessRefreshRecent() {
  const sel = $("selRecent");
  if (!sel) return;
  try {
    const d = await (await fetch("/api/recent-projects")).json();
    const known = new Set(Array.from($("selProject").options).map((o) => o.value));
    const items = (d.recent || []).filter((r) => known.has(r.path));
    sel.innerHTML =
      `<option value="">${currentLang === "tr" ? "Son projeler…" : "Recent projects…"}</option>` +
      items.map((r) => `<option value="${r.path}">${r.name}</option>`).join("");
  } catch (_) {
    /* ignore */
  }
}

async function initSession() {
  sess.source = $("selProject")?.value || null;
  sessReset();
  $("btnUndo")?.addEventListener("click", sessUndo);
  $("btnRedo")?.addEventListener("click", sessRedo);
  $("selRecent")?.addEventListener("change", (e) => {
    const p = e.target.value;
    if (!p) return;
    $("selProject").value = p;
    $("selProject").dispatchEvent(new Event("change"));
    e.target.value = "";
  });
  // Edits happen through the inspector inputs; commit once they settle.
  for (const ev of ["input", "change"]) $("inspectorBody")?.addEventListener(ev, sessScheduleCommit);
  // A project (re)load resets history; programmatic replacements (wizard) commit as one command.
  document.addEventListener("detforge:project", async () => {
    sess.source = $("selProject")?.value || null;
    sessReset();
    await fetch("/api/autosave/clear", { method: "POST" }).catch(() => {});
    sessRefreshRecent();
  });
  document.addEventListener("keydown", (e) => {
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    const tag = (e.target?.tagName || "").toLowerCase();
    if (tag === "input" || tag === "textarea" || tag === "select" || e.target?.isContentEditable) return;
    const k = e.key.toLowerCase();
    if (k === "z" && !e.shiftKey) { e.preventDefault(); sessUndo(); }
    else if (k === "y" || (k === "z" && e.shiftKey)) { e.preventDefault(); sessRedo(); }
  });
  $("btnDiag")?.addEventListener("click", async () => {
    try {
      const res = await fetch("/api/diagnostics", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ project: project || null }),
      });
      const d = await res.json();
      if (!res.ok) throw new Error(d.message || d.error || res.status);
      alert(t("msgDiagOk").replace("{file}", d.file));
    } catch (e) {
      alert(t("msgDiagErr") + e.message);
    }
  });
  await sessRefreshRecent();
  // Crash recovery: offer the autosaved project if one was left behind (skip in headless capture).
  if (_dfUrlParams.get("capture") === "1") return;
  try {
    const a = await (await fetch("/api/autosave")).json();
    if (a.exists && a.project) {
      const msg =
        currentLang === "tr"
          ? `Kaydedilmemiş otomatik kayıt bulundu (${a.project.name}). Kurtarılsın mı?`
          : `An unsaved autosave was found (${a.project.name}). Recover it?`;
      if (window.confirm(msg)) {
        project = a.project;
        if (a.source) sess.source = a.source;
        sessReset();
        await sessRestore(sessSnap());
        setAdvisory(`✓ ${currentLang === "tr" ? "Kurtarıldı" : "Recovered"}: ${project.name}`);
      } else {
        await fetch("/api/autosave/clear", { method: "POST" });
      }
    }
  } catch (_) {
    /* ignore */
  }
}


// === Calibration & Holdout Tab (df-calibrate API) ===
const FLEXRAY_3075_PRESET = [
  [252.15, 14794], [254.15, 18246], [258.65, 23640], [263.15, 29274],
  [268.15, 45374], [273.15, 51900], [278.15, 59840], [283.15, 77494],
  [288.15, 105552], [293.15, 146426], [298.15, 182484],
];
const N2014_PMT_HV_PRESET = [
  [780.0, 0.5848], [800.0, 0.6993], [820.0, 0.9383], [840.0, 1.1147], [860.0, 1.3369],
  [880.0, 1.6124], [900.0, 1.9063], [920.0, 2.3033], [950.0, 2.9204], [980.0, 3.7579],
];
const N2014_PMT_TTS_PRESET = [
  [10.3, 2], [10.4, 2], [10.5, 3], [10.6, 10], [10.7, 18], [10.8, 25], [10.9, 46],
  [11.0, 51], [11.1, 73], [11.2, 68], [11.3, 83], [11.4, 78], [11.5, 94], [11.6, 66],
  [11.7, 74], [11.8, 74], [11.9, 72], [12.0, 61], [12.1, 62], [12.2, 52], [12.3, 55],
  [12.4, 45], [12.5, 48], [12.6, 47], [12.7, 36], [12.8, 29], [12.9, 36], [13.0, 25],
  [13.1, 8], [13.2, 9], [13.3, 2], [13.4, 1],
];
const N2014_PMT_DCR_PRESET = [
  [5.0, 102.72], [10.0, 62.43], [15.0, 28.43], [20.0, 13.41],
];

async function loadCalibDatasets() {
  const el = $("calibDatasetList");
  if (!el) return;
  try {
    const res = await fetch("/api/calib-datasets");
    const list = await res.json();
    el.innerHTML = list
      .map((d) => `<div style="margin-bottom:4px;"><b>#${d.id}</b> [${d.role}] ${d.name} <span class="muted">(${d.target_engine})</span></div>`)
      .join("");
  } catch (e) {
    el.textContent = `${tf("errOf", { what: t("lblDatasetCatalog") })}: ${e.message}`;
  }
}

function parseCalibTextarea() {
  const raw = ($("txtCalibPoints")?.value || "").trim();
  const pts = [];
  for (const ln of raw.split(/\r?\n/)) {
    const s = ln.trim();
    if (!s || s.startsWith("#") || s.startsWith("%")) continue;
    const nums = s.replace(/[,;\t]+/g, " ").split(/\s+/).map(Number).filter(Number.isFinite);
    if (nums.length >= 2) pts.push([nums[0], nums[1]]);
  }
  return pts;
}

function loadFlexRayPreset() {
  const mode = $("selCalibMode")?.value || "dcr-temp";
  if (!$("txtCalibPoints")) return;
  if (mode === "pmt-hv") {
    $("txtCalibPoints").value =
      "# NNVT N2014 PMT HV Gain (EC, Zenodo 23512976, CC-BY-4.0, Processed/SPE_Gain/*.root)\n" +
      "# hv_V, gain_1e6\n" +
      N2014_PMT_HV_PRESET.map((p) => `${p[0]}, ${p[1]}`).join("\n");
  } else if (mode === "pmt-tts") {
    $("txtCalibPoints").value =
      "# NNVT N2014 PMT Effective TTS at 950 V (EC, Zenodo 23512976, CC-BY-4.0, 405 nm laser)\n" +
      "# time_ns, counts\n" +
      N2014_PMT_TTS_PRESET.map((p) => `${p[0]}, ${p[1]}`).join("\n");
  } else if (mode === "pmt-dcr") {
    $("txtCalibPoints").value =
      "# NNVT N2014 PMT Steady-State DCR at 800 V (EC, Zenodo 23512976, CC-BY-4.0, 490 min)\n" +
      "# threshold_mV, dcr_Hz\n" +
      N2014_PMT_DCR_PRESET.map((p) => `${p[0]}, ${p[1]}`).join("\n");
  } else {
    if ($("selCalibMode")) $("selCalibMode").value = "dcr-temp";
    $("txtCalibPoints").value =
      "# FleX-RAY Hamamatsu S13360-3075CS (V_bias=56V, Zenodo 10639136, CC-BY-4.0)\n" +
      "# temp_K, dcr_cps\n" +
      FLEXRAY_3075_PRESET.map((p) => `${p[0]}, ${p[1]}`).join("\n");
  }
}

function drawCalibPlots() {
  if (!lastCalibFit || !lastCalibPoints.length) return;
  const xs = lastCalibPoints.map((p) => p[0]);
  const ys = lastCalibPoints.map((p) => p[1]);
  const yp = lastCalibFit.y_pred || [];
  const res = lastCalibFit.residuals || [];
  const xMin = Math.min(...xs), xMax = Math.max(...xs);
  const yMin = Math.min(0, ...ys, ...yp), yMax = Math.max(...ys, ...yp) * 1.08 || 1;

  const cFit = $("canvasCalibFit");
  if (cFit) {
    const { ctx, w, h } = prepCanvas(cFit);
    const pad = { left: 58, right: 28, top: 18, bottom: 26 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const ySc = niceScale(yMin, yMax, 5);
    drawNiceYAxis(ctx, pad, plotW, plotH, ySc.niceMin, ySc.niceMax, lastCalibFit.fitted_p1_unit || "y", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, "x", 6);
    const xSpan = Math.max(1e-12, xMax - xMin);
    const ySpan = Math.max(1e-12, ySc.niceMax - ySc.niceMin);
    const mx = (v) => pad.left + ((v - xMin) / xSpan) * plotW;
    const my = (v) => pad.top + plotH - ((v - ySc.niceMin) / ySpan) * plotH;

    ctx.save(); ctx.strokeStyle = "#10b981"; ctx.lineWidth = 2.2; ctx.beginPath();
    xs.forEach((x, i) => { if (i === 0) ctx.moveTo(mx(x), my(yp[i])); else ctx.lineTo(mx(x), my(yp[i])); });
    ctx.stroke(); ctx.restore();

    ctx.save(); ctx.fillStyle = "#38bdf8";
    xs.forEach((x, i) => { ctx.beginPath(); ctx.arc(mx(x), my(ys[i]), 3.5, 0, Math.PI * 2); ctx.fill(); });
    ctx.restore();
    drawWatermark(ctx, w, h);
  }

  const cRes = $("canvasCalibResid");
  if (cRes && res.length) {
    const { ctx, w, h } = prepCanvas(cRes);
    const pad = { left: 58, right: 28, top: 18, bottom: 26 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const rAbs = Math.max(1e-6, ...res.map((v) => Math.abs(v))) * 1.15;
    const rSc = niceScale(-rAbs, rAbs, 5);
    drawNiceYAxis(ctx, pad, plotW, plotH, rSc.niceMin, rSc.niceMax, "Δy", 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, "x", 6);
    const xSpan = Math.max(1e-12, xMax - xMin);
    const rSpan = Math.max(1e-12, rSc.niceMax - rSc.niceMin);
    const mx = (v) => pad.left + ((v - xMin) / xSpan) * plotW;
    const my = (v) => pad.top + plotH - ((v - rSc.niceMin) / rSpan) * plotH;

    ctx.save(); ctx.strokeStyle = "rgba(148,163,184,0.4)"; ctx.setLineDash([4, 3]);
    ctx.beginPath(); ctx.moveTo(pad.left, my(0)); ctx.lineTo(pad.left + plotW, my(0)); ctx.stroke();
    ctx.restore();

    ctx.save(); ctx.fillStyle = "#f59e0b";
    xs.forEach((x, i) => { ctx.beginPath(); ctx.arc(mx(x), my(res[i]), 3.5, 0, Math.PI * 2); ctx.fill(); });
    ctx.restore();
    drawWatermark(ctx, w, h);
  }
}

async function runCalibFitUi() {
  const pts = parseCalibTextarea();
  if (pts.length < 3) { setAdvisory(currentLang === "tr" ? "En az 3 (x, y) noktası girin." : "Enter at least 3 (x, y) measurement points.", "warn-text"); return; }
  lastCalibPoints = pts;
  const mode = $("selCalibMode")?.value || "dcr-temp";
  try {
    const res = await fetch("/api/calib-fit", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode, points: pts }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Calibration fit failed");
    lastCalibFit = d;
    syncHoldoutButton();
    if ($("calibMetrics")) {
      $("calibMetrics").innerHTML = `
        <div class="metric-card"><span>${d.fitted_p1_name}</span><strong>${d.fitted_p1.toFixed(4)} ${d.fitted_p1_unit}</strong><small>${d.dataset_ref}</small></div>
        <div class="metric-card"><span>${d.fitted_p2_name}</span><strong>${d.fitted_p2.toFixed(5)} ${d.fitted_p2_unit}</strong><small>${d.points_used} points</small></div>
        <div class="metric-card"><span>${currentLang === "tr" ? "Uyum İyiliği" : "Goodness of Fit"}</span><strong>R² = ${d.r_squared.toFixed(4)}</strong><small>χ²/dof = ${d.chi2_red.toFixed(2)} · RMSE = ${d.rmse.toFixed(3)}</small></div>
      `;
    }
    drawCalibPlots();
    setAdvisory(`✓ ${d.summary}`);
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblCalibration") })}: ${e.message}`, "err-text");
  }
}

/** Holdout check is possible only for a fit model that has a library holdout set (from the fit report). */
function syncHoldoutButton() {
  const b = $("btnRunHoldout");
  if (!b) return;
  const fitMode = lastCalibFit?.mode;
  const stale = fitMode && fitMode !== $("selCalibMode")?.value;
  b.disabled = !lastCalibFit || stale || !lastCalibFit.holdout_set;
  b.title = !lastCalibFit
    ? t("holdoutNeedFit")
    : stale
    ? t("holdoutStaleFit")
    : lastCalibFit.holdout_set
    ? tf("holdoutUsesSet", { set: lastCalibFit.holdout_set })
    : tf("holdoutNoSet", { mode: fitMode });
}

async function runCalibHoldoutUi() {
  if (!lastCalibFit) { setAdvisory(t("holdoutNeedFit"), "warn-text"); return; }
  const holdSet = lastCalibFit.holdout_set;
  if (!holdSet) { setAdvisory(tf("holdoutNoSet", { mode: lastCalibFit.mode }), "warn-text"); return; }
  const pts = parseCalibTextarea();
  // points used in the fit are not independent: scoring them is not a holdout check
  const key = (p) => p.map((v) => Number(v).toPrecision(10)).join(",");
  const fitKeys = new Set((lastCalibPoints || []).map(key));
  if (pts.length && pts.every((p) => fitKeys.has(key(p)))) { setAdvisory(t("holdoutSamePoints"), "warn-text"); return; }
  try {
    const res = await fetch("/api/calib-holdout", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        holdout_set: holdSet,
        fit_mode: lastCalibFit.mode,
        calibrated_p1: lastCalibFit.fitted_p1,
        calibrated_p2: lastCalibFit.fitted_p2,
        holdout_points: pts,
      }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Holdout check failed");
    const okHold = d.passed_benchmark && d.independent !== false;
    setAdvisory(`${okHold ? "✓" : "⚠"} ${d.summary}`, okHold ? "" : "warn-text");
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblHoldout") })}: ${e.message}`, "err-text");
  }
}

async function handleCalibFileUpload(ev) {
  const f = ev.target?.files?.[0];
  if (!f) return;
  const text = await f.text();
  if (f.name.toLowerCase().endsWith(".json")) {
    try {
      const res = await fetch("/api/import-npes", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ json_text: text }),
      });
      const sp = await res.json();
      if (!res.ok) throw new Error(sp.error || "NPES import failed");
      if ($("selCalibMode")) $("selCalibMode").value = "spectrum-scale";
      if ($("txtCalibPoints")) {
        $("txtCalibPoints").value =
          `# NPES ${sp.schema_version} | ${sp.detector} | ${sp.source_nuclide} | total=${sp.total_counts}\n` +
          sp.points.map((p) => `${p[0].toFixed(3)}, ${p[1]}`).join("\n");
      }
      setAdvisory(`✓ ${tf("msgImportedSpectrum", { v: sp.schema_version, n: sp.points.length, det: sp.detector })}`);
    } catch (e) {
      setAdvisory(`${tf("errOf", { what: t("lblNPESImport") })}: ${e.message}`, "err-text");
    }
  } else if ($("txtCalibPoints")) {
    $("txtCalibPoints").value = text;
    setAdvisory(`✓ ${tf("msgLoaded", { name: f.name })}`);
  }
}


function closeAllDropdowns() {
  $("enginesPopover")?.classList.add("hidden");
  $("filePopover")?.classList.add("hidden");
  $("helpPopover")?.classList.add("hidden");
}

function renderEnginesPopover() {
  const el = $("enginesPopoverList");
  if (!el || !lastEngines?.engines) return;
  el.innerHTML = lastEngines.engines
    .map((e) => {
      const pill = e.available
        ? '<span style="color:var(--ok-accent); font-weight:700;">READY</span>'
        : `<span style="color:var(--muted);">${e.optional ? (currentLang === "tr" ? "İsteğe bağlı" : "Optional") : "OFF"}</span>`;
      return `<div class="pop-eng-row"><span>${e.name.split(" (")[0]}</span>${pill}</div>`;
    })
    .join("");
}


async function loadEvBenchmarks() {
  const tb = $("evBenchBody");
  if (!tb) return;
  try {
    const res = await fetch("/api/ev-benchmarks");
    const d = await res.json();
    if (!res.ok || !Array.isArray(d.studies)) return;
    tb.innerHTML = d.studies
      .map((s) => `<tr style="border-bottom:1px solid var(--border-soft); text-align:right;">
        <td style="text-align:left; padding:3px 4px; color:var(--text-strong);">${s.id}</td>
        <td style="text-align:left; padding:3px 4px; color:var(--muted);">${s.readout} · ${s.surface}</td>
        <td style="padding:3px 4px;">${s.lce_pct.toFixed(2)}</td>
        <td style="padding:3px 4px;">${s.fwhm_pct.toFixed(2)}</td>
        <td style="padding:3px 4px;">${s.mean_pe.toFixed(0)}</td>
        <td style="padding:3px 4px;">${s.ctr_stage4_ps.toFixed(1)}</td>
        <td style="padding:3px 4px; color:var(--ok-accent); font-weight:700;">${s.ctr_stage5_doi_ps.toFixed(1)}</td>
        <td style="padding:3px 4px;">${s.doi_fwhm_mm != null ? s.doi_fwhm_mm.toFixed(2) : "—"}</td>
      </tr>`)
      .join("");
  } catch (e) {
    tb.innerHTML = `<tr><td colspan="8" class="muted">EV load error: ${e.message}</td></tr>`;
  }
}

async function applyCalibToProject() {
  if (!lastCalibFit) { setAdvisory(currentLang === "tr" ? "Önce kalibrasyon fitini çalıştırın." : "Run calibration fit first.", "warn-text"); return; }
  if (!project?.sensor) { setAdvisory(currentLang === "tr" ? "Aktif proje yüklü değil." : "No active project loaded.", "warn-text"); return; }
  const mode = $("selCalibMode")?.value || "dcr-temp";
  const supported = ["dcr-temp", "pmt-hv", "pmt-tts", "pmt-dcr"];
  if (!supported.includes(mode)) {
    setAdvisory(currentLang === "tr"
      ? "Doğrudan proje sensör enjeksiyonu SiPM DCR(T) ve PMT HV/TTS/DCR modelleri için aktiftir."
      : "Direct project sensor override is supported for SiPM DCR(T) and PMT HV/TTS/DCR models.", "warn-text");
    return;
  }
  if (!lastRun) {
    setAdvisory(currentLang === "tr" ? "Baz (kalibrasyon öncesi) çalışma hesaplanıyor..." : "Computing baseline (pre-calibration) study...");
    await runStudy();
  }
  baselineRunBeforeCalib = lastRun ? JSON.parse(JSON.stringify(lastRun)) : null;

  let appliedLabel = "";
  let appliedSub = "";
  if (mode === "dcr-temp") {
    const dcrKcps = lastCalibFit.fitted_p1 / 1000.0;
    const alpha = lastCalibFit.fitted_p2;
    project.sensor.calibrated_dcr_kcps = Number(dcrKcps.toFixed(3));
    project.sensor.calibrated_dcr_temp_coeff_per_k = Number(alpha.toFixed(6));
    appliedLabel = `${dcrKcps.toFixed(2)} kcps`;
    appliedSub = `α = ${alpha.toFixed(4)} 1/K (FleX-RAY EC)`;
  } else if (mode === "pmt-hv") {
    const g0 = lastCalibFit.fitted_p1;
    const beta = lastCalibFit.fitted_p2;
    project.sensor.calibrated_pmt_gain_at_v0_1e6 = Number(g0.toFixed(4));
    project.sensor.calibrated_pmt_hv_exponent = Number(beta.toFixed(4));
    appliedLabel = `G₀ = ${g0.toFixed(3)}×10⁶`;
    appliedSub = `β = ${beta.toFixed(3)} (N2014 PMT EC)`;
  } else if (mode === "pmt-tts") {
    const tts = lastCalibFit.fitted_p2;
    project.sensor.calibrated_pmt_tts_sigma_ns = Number(tts.toFixed(4));
    appliedLabel = `TTS σ = ${tts.toFixed(3)} ns`;
    appliedSub = `t₀ = ${lastCalibFit.fitted_p1.toFixed(2)} ns (N2014 PMT EC)`;
  } else if (mode === "pmt-dcr") {
    const dcr10 = lastCalibFit.fitted_p1 * Math.exp(-10.0 / Math.max(0.5, lastCalibFit.fitted_p2));
    project.sensor.calibrated_pmt_dcr_hz = Number(dcr10.toFixed(2));
    appliedLabel = `${dcr10.toFixed(1)} Hz (@10 mV)`;
    appliedSub = `DCR₀ = ${lastCalibFit.fitted_p1.toFixed(1)} Hz (N2014 PMT EC)`;
  }

  setAdvisory(currentLang === "tr" ? `Kalibre EC parametreleri uygulanıyor: ${appliedLabel}...` : `Applying calibrated EC overrides: ${appliedLabel}...`);
  await runStudy();

  const bFit = baselineRunBeforeCalib?.report?.analysis?.mca?.fit;
  const aFit = lastRun?.report?.analysis?.mca?.fit;
  const bPeak = bFit?.mean_mv ?? baselineRunBeforeCalib?.report?.analysis?.mean_peak_mv ?? 0;
  const aPeak = aFit?.mean_mv ?? lastRun?.report?.analysis?.mean_peak_mv ?? 0;
  const bFwhm = bFit?.resolution_pct ?? 0;
  const aFwhm = aFit?.resolution_pct ?? 0;
  if ($("calibBeforeAfter")) {
    const dPeak = aPeak - bPeak;
    const dFwhm = aFwhm - bFwhm;
    $("calibBeforeAfter").innerHTML = `
      <div class="metric-card"><span>Applied EC Override</span><strong>${appliedLabel}</strong><small>${appliedSub}</small></div>
      <div class="metric-card"><span>Photopeak (Before → After)</span><strong>${bPeak.toFixed(1)} → ${aPeak.toFixed(1)} mV</strong><small>Δ = ${dPeak >= 0 ? "+" : ""}${dPeak.toFixed(2)} mV</small></div>
      <div class="metric-card"><span>FWHM % (Before → After)</span><strong>${bFwhm.toFixed(2)}% → ${aFwhm.toFixed(2)}%</strong><small>Δ = ${dFwhm >= 0 ? "+" : ""}${dFwhm.toFixed(2)}% (${currentLang === "tr" ? "MCA'da mor kesikli=önce" : "purple dashed in MCA = before"})</small></div>
    `;
  }
  drawMcaPlot();
  setAdvisory(currentLang === "tr"
    ? `✓ Kalibrasyon projeye uygulandı ve Önce/Sonra karşılaştırması güncellendi.`
    : `✓ Applied EC calibration to project and updated Before/After MCA overlay.`);
}

// === Hardware Bridge Tab (Oscilloscope / PMT1-PMT2 / STM32 CSV + live chi2/dof) ===
function loadHwDemoPmt() {
  // Generate realistic 2-channel negative-going PMT1-PMT2 scope CSV around active MCA or default 110 mV
  const peakMv = lastRun?.report?.analysis?.mca?.fit?.mean_mv || 110.0;
  const sigMv = Math.max(8, peakMv * 0.09);
  const lines = ["# time_ns, pmt1_mV, pmt2_mV (Demo LeCroy PMT1-PMT2 Oscilloscope Capture)"];
  const nEvents = 42;
  const pulses1 = [];
  const pulses2 = [];
  let s = 202604;
  const rnd = () => { s = (s * 1664525 + 1013904223) >>> 0; return s / 4294967296; };
  const rndN = () => Math.sqrt(-2 * Math.log(Math.max(1e-7, rnd()))) * Math.cos(2 * Math.PI * rnd());
  for (let k = 0; k < nEvents; k++) {
    const t0 = 25 + k * 42 + rnd() * 6;
    const a1 = Math.max(30, peakMv + rndN() * sigMv);
    pulses1.push([t0, a1]);
    if (k % 5 !== 0) {
      pulses2.push([t0 + 1.2 + rndN() * 0.45, Math.max(30, peakMv * 0.94 + rndN() * sigMv)]);
    }
  }
  const tEnd = 25 + nEvents * 42 + 25;
  for (let t = 0; t <= tEnd; t += 1.0) {
    let v1 = rndN() * 1.4;
    let v2 = rndN() * 1.4;
    for (const [t0, a] of pulses1) {
      if (Math.abs(t - t0) < 12) v1 -= a * Math.exp(-0.5 * Math.pow((t - t0) / 2.0, 2));
    }
    for (const [t0, a] of pulses2) {
      if (Math.abs(t - t0) < 12) v2 -= a * Math.exp(-0.5 * Math.pow((t - t0) / 2.0, 2));
    }
    lines.push(`${t.toFixed(1)},${v1.toFixed(2)},${v2.toFixed(2)}`);
  }
  if ($("selHwFormat")) $("selHwFormat").value = "pmt-pair";
  if ($("selHwPolarity")) $("selHwPolarity").value = "auto";
  if ($("txtHwCsv")) $("txtHwCsv").value = lines.join("\n");
  runHardwareBridgeUi();
}

function loadHwDemoStm32() {
  const target = $("selHwTarget")?.value || "mca";
  const peakMv = lastRun?.report?.analysis?.mca?.fit?.mean_mv || 110.0;
  const sigMv = Math.max(6, peakMv * 0.08);
  const dtExp = lastCoinc?.expected_dt_ns ?? 1.0;
  const lines = ["event_id,t1_ns,v1_mv,t2_ns,v2_mv"];
  let s = 918273;
  const rnd = () => { s = (s * 1664525 + 1013904223) >>> 0; return s / 4294967296; };
  const rndN = () => Math.sqrt(-2 * Math.log(Math.max(1e-7, rnd()))) * Math.cos(2 * Math.PI * rnd());
  for (let i = 0; i < 320; i++) {
    const t1 = i * 800.0 + rnd() * 50.0;
    const isCompton = rnd() < 0.42;
    const v1 = isCompton ? (28 + rnd() * peakMv * 0.68) : Math.max(28, peakMv + rndN() * sigMv);
    const dt = (target === "tof" ? dtExp : 1.1) + rndN() * 0.35;
    const v2 = (rnd() < 0.88) ? Math.max(28, peakMv * 0.95 + rndN() * sigMv) : 8.0;
    lines.push(`${i},${t1.toFixed(2)},${v1.toFixed(2)},${(t1 + dt).toFixed(2)},${v2.toFixed(2)}`);
  }
  if ($("selHwFormat")) $("selHwFormat").value = "stm32";
  if ($("txtHwCsv")) $("txtHwCsv").value = lines.join("\n");
  runHardwareBridgeUi();
}

function drawHwBridgePlots() {
  if (!lastHwBridge) return;
  const d = lastHwBridge;
  const cmp = d.comparison;

  const cCmp = $("canvasHwCompare");
  if (cCmp) {
    const { ctx, w, h } = prepCanvas(cCmp);
    const pad = { left: 54, right: 18, top: 18, bottom: 28 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const xs = cmp ? (d.hist_x_unit === "ns" ? (lastCoinc?.tof_bin_centers_ns || d.hist_x) : (lastRun?.report?.analysis?.mca?.bin_centers_mv || d.hist_x)) : d.hist_x;
    const expY = cmp ? cmp.aligned_exp_counts : d.hist_counts;
    const simY = cmp ? cmp.scaled_sim_counts : [];
    const n = Math.min(xs.length, expY.length);
    if (n >= 2) {
      const yMax = Math.max(1, ...expY.slice(0, n), ...simY.slice(0, n)) * 1.15;
      drawNiceYAxis(ctx, pad, plotW, plotH, 0, yMax, "cnt", 5);
      drawNiceXAxis(ctx, pad, plotW, plotH, xs[0], xs[n - 1], d.hist_x_unit, 6);
      const bw = plotW / n;
      ctx.fillStyle = "rgba(244, 114, 182, 0.48)";
      for (let i = 0; i < n; i++) {
        const y = pad.top + plotH - (expY[i] / yMax) * plotH;
        ctx.fillRect(pad.left + i * bw + 0.5, y, Math.max(1.5, bw - 1), Math.max(0, pad.top + plotH - y));
      }
      if (simY.length >= n) {
        ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 2.2; ctx.beginPath();
        for (let i = 0; i < n; i++) {
          const x = pad.left + (i + 0.5) * bw;
          const y = pad.top + plotH - (simY[i] / yMax) * plotH;
          if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
        }
        ctx.stroke();
      }
      drawWatermark(ctx, w, h);
    }
  }

  const cRes = $("canvasHwResid");
  if (cRes && cmp?.pull_residuals?.length) {
    const { ctx, w, h } = prepCanvas(cRes);
    const pad = { left: 50, right: 18, top: 18, bottom: 28 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const pulls = cmp.pull_residuals;
    const pMax = Math.max(3.0, ...pulls.map((v) => Math.abs(v))) * 1.12;
    drawNiceYAxis(ctx, pad, plotW, plotH, -pMax, pMax, "σ", 5);
    const xs = d.hist_x_unit === "ns" ? (lastCoinc?.tof_bin_centers_ns || d.hist_x) : (lastRun?.report?.analysis?.mca?.bin_centers_mv || d.hist_x);
    if (xs.length >= 2) drawNiceXAxis(ctx, pad, plotW, plotH, xs[0], xs[xs.length - 1], d.hist_x_unit, 6);
    const my = (v) => pad.top + plotH - ((v + pMax) / (2 * pMax)) * plotH;

    // 0, ±1σ, ±2σ guides
    ctx.save();
    for (const [lvl, col] of [[0, "rgba(148,163,184,0.5)"], [1, "rgba(52,211,153,0.4)"], [-1, "rgba(52,211,153,0.4)"], [2, "rgba(251,191,36,0.35)"], [-2, "rgba(251,191,36,0.35)"]]) {
      if (Math.abs(lvl) <= pMax) {
        ctx.strokeStyle = col;
        ctx.setLineDash(lvl === 0 ? [] : [4, 3]);
        ctx.beginPath(); ctx.moveTo(pad.left, my(lvl)); ctx.lineTo(pad.left + plotW, my(lvl)); ctx.stroke();
      }
    }
    ctx.restore();

    const bw = plotW / pulls.length;
    const y0 = my(0);
    for (let i = 0; i < pulls.length; i++) {
      const y = my(pulls[i]);
      ctx.fillStyle = Math.abs(pulls[i]) > 2.0 ? "#f87171" : "#f59e0b";
      ctx.fillRect(pad.left + i * bw + 1, Math.min(y, y0), Math.max(2, bw - 2), Math.max(1, Math.abs(y - y0)));
    }
    drawWatermark(ctx, w, h);
  }

  const cWv = $("canvasHwWave");
  if (cWv && d.preview_t_ns?.length >= 2) {
    const { ctx, w, h } = prepCanvas(cWv);
    const pad = { left: 50, right: 16, top: 14, bottom: 24 };
    const plotW = w - pad.left - pad.right, plotH = h - pad.top - pad.bottom;
    const ts = d.preview_t_ns;
    const v1 = d.preview_ch1_mv;
    const v2 = d.preview_ch2_mv || [];
    const vMin = Math.min(0, ...v1, ...v2);
    const vMax = Math.max(30, ...v1, ...v2) * 1.1;
    drawNiceYAxis(ctx, pad, plotW, plotH, vMin, vMax, "mV", 4);
    drawNiceXAxis(ctx, pad, plotW, plotH, ts[0], ts[ts.length - 1], "ns", 6);
    const mx = (v) => pad.left + ((v - ts[0]) / Math.max(1e-9, ts[ts.length - 1] - ts[0])) * plotW;
    const my = (v) => pad.top + plotH - ((v - vMin) / Math.max(1e-9, vMax - vMin)) * plotH;

    const thr = Number($("inpHwThresh")?.value) || 25;
    ctx.save(); ctx.strokeStyle = "rgba(248,113,113,0.75)"; ctx.setLineDash([5, 3]);
    ctx.beginPath(); ctx.moveTo(pad.left, my(thr)); ctx.lineTo(pad.left + plotW, my(thr)); ctx.stroke();
    ctx.restore();

    const drawTr = (arr, col) => {
      if (!arr.length) return;
      ctx.strokeStyle = col; ctx.lineWidth = 1.5; ctx.beginPath();
      arr.forEach((v, i) => { if (i === 0) ctx.moveTo(mx(ts[i]), my(v)); else ctx.lineTo(mx(ts[i]), my(v)); });
      ctx.stroke();
    };
    drawTr(v1, "#38bdf8");
    drawTr(v2, "#f59e0b");
    drawWatermark(ctx, w, h);
  }
}

function renderHwMetrics() {
  const d = lastHwBridge;
  if (!d || !$("hwMetrics")) return;
  const cmp = d.comparison;
  const isTr = currentLang === "tr";
  $("hwMetrics").innerHTML = `
    <div class="metric-card"><span>${isTr ? "Format / Polarite" : "Format / Polarity"}</span><strong>${d.detected_format}</strong><small>${d.rows_parsed} ${isTr ? "satır" : "rows"} · ${d.channels} ch · ${d.polarity_used}</small></div>
    <div class="metric-card"><span>${isTr ? "Eşik Sayımı (Ch1 / Ch2)" : "Threshold Counts (Ch1 / Ch2)"}</span><strong>${d.ch1_counts} / ${d.ch2_counts}</strong><small>${isTr ? "Ort" : "Mean"}: ${d.mean_ch1_mv.toFixed(1)} / ${d.mean_ch2_mv.toFixed(1)} mV</small></div>
    <div class="metric-card"><span>${isTr ? "Çakışma & Δt" : "Coincidence & Δt"}</span><strong>${d.coincidence_counts} ${isTr ? "çift" : "pairs"}</strong><small>${d.mean_dt_ns != null ? `Δt = ${d.mean_dt_ns.toFixed(2)} ± ${d.std_dt_ns.toFixed(2)} ns` : `${d.coinc_rate_khz.toFixed(2)} kHz`}</small></div>
    <div class="metric-card"><span>${isTr ? "Simülasyon χ²/dof" : "Simulation χ²/dof"}</span><strong>${cmp ? cmp.chi2_per_dof.toFixed(3) : "—"}</strong><small>${cmp ? `dof=${cmp.dof} · r=${cmp.pearson_r.toFixed(3)} · KS=${cmp.ks_statistic.toFixed(3)}` : (isTr ? "Karşılaştırma için simülasyon çalıştırın" : "Run a simulation to compare")}</small></div>
  `;
}

async function runHardwareBridgeUi() {
  const csv_text = ($("txtHwCsv")?.value || "").trim();
  if (!csv_text) { setAdvisory(currentLang === "tr" ? "Önce bir donanım CSV yükleyin veya Demo butonuna tıklayın." : "Upload a hardware CSV or click a Demo button first.", "warn-text"); return; }
  const target = $("selHwTarget")?.value || "mca";
  let sim_x = [];
  let sim_counts = [];
  if (target === "tof" && lastCoinc?.tof_bin_centers_ns?.length) {
    sim_x = lastCoinc.tof_bin_centers_ns;
    sim_counts = lastCoinc.tof_counts.map(Number);
  } else if (lastRun?.report?.analysis?.mca?.bin_centers_mv?.length) {
    sim_x = lastRun.report.analysis.mca.bin_centers_mv;
    sim_counts = lastRun.report.analysis.mca.counts.map(Number);
  }
  try {
    const res = await fetch("/api/hardware-bridge", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        csv_text,
        format: $("selHwFormat")?.value || "auto",
        polarity: $("selHwPolarity")?.value || "auto",
        threshold_mv: Number($("inpHwThresh")?.value) || 25,
        coincidence_window_ns: Number($("inpHwWin")?.value) || 15,
        compare_target: target,
        sim_x,
        sim_counts,
      }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Hardware bridge failed");
    lastHwBridge = d;
    renderHwMetrics();
    drawHwBridgePlots();
    setAdvisory(`✓ ${d.summary}`);
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblHardwareBridge") })}: ${e.message}`, "err-text");
  }
}


// === Commit 4: Run History A/B/C Overlay, Experiment Wizard, Save Project & Custom Catalog ===
const ISO_FIELD_NAME = "isotope";
const ISO_TOKENS = {
  cs137: "Cs-137",
  co60: "Co-60",
  na22: "Na-22",
  am241: "Am-241",
  muon: "Cosmic-Muon",
};

function recordRunInHistory(runData) {
  const rep = runData?.report;
  const an = rep?.analysis;
  if (!an?.mca?.counts?.length) return;
  const idx = runHistory.length + 1;
  const scintShort = (project?.scintillator_component_id || "scint").split(".").pop();
  const senShort = (project?.sensor?.component_id || "sen").split(".").pop();
  const fit = an.mca.fit;
  const fwhmNum = fit ? Number(fit.resolution_pct) : null;
  const fwhm = fwhmNum != null && Number.isFinite(fwhmNum) ? fwhmNum.toFixed(1) : "—";
  const label = `#${idx} ${scintShort}+${senShort} (${fwhm}%)`;
  const color = HISTORY_COLORS[(idx - 1) % HISTORY_COLORS.length];
  const kevPerMv = an.energy_scale_kev_per_mv > 0 ? an.energy_scale_kev_per_mv : 1.0;
  const peakMv = fit ? Number(fit.mean_mv) : Number(an.mean_peak_mv || 0);
  const peakKev = an.energy_scale_kev_per_mv > 0 ? peakMv * an.energy_scale_kev_per_mv : null;
  const noiseMv = Math.max(1e-6, Number(an.baseline_noise_rms_mv || 0));
  const snr = peakMv / noiseMv;
  const lcePct = Number(project?.sensor?.optical_collection_eff || 0) * 100.0;
  const effPct = Number(an.detected_fraction_pct || 0);
  const sh = rep?.shielding;
  const bTag = (sh?.build_up_factor ?? rep?.build_up_factor) != null
    ? `, B=${(sh?.build_up_factor ?? rep?.build_up_factor).toFixed(2)}`
    : "";
  const shieldingText = sh && sh.layers?.length
    ? `${sh.layers.map((l) => `${l.material} ${l.thickness_mm.toFixed(1)}mm`).join("+")} (${(sh.total_transmission * 100).toFixed(1)}%${bTag})`
    : "None";
  runHistory.push({
    id: idx,
    label,
    color,
    kevPerMv,
    detector: `${scintShort} + ${senShort}`,
    isotope: project?.source?.isotope || `${Number(an.primary_energy_kev || 0).toFixed(0)} keV`,
    peakMv,
    peakKev,
    fwhmPct: fwhmNum,
    lcePct,
    effPct,
    snr,
    shieldingText,
    mca: {
      bin_centers_mv: [...an.mca.bin_centers_mv],
      counts: [...an.mca.counts],
    },
  });
  if (runHistory.length > 8) {
    const removed = runHistory.shift();
    if (removed) selectedHistoryIds.delete(removed.id);
  }
  renderRunHistoryBar();
}

function renderRunHistoryBar() {
  const bar = $("mcaHistoryBar");
  const box = $("mcaHistoryPills");
  if (!bar || !box) return;
  if (runHistory.length === 0) {
    bar.classList.add("hidden");
    $("mcaHistoryTableWrap")?.classList.add("hidden");
    return;
  }
  bar.classList.remove("hidden");
  box.innerHTML = runHistory
    .map((h) => {
      const active = selectedHistoryIds.has(h.id) ? "active" : "";
      return `<button type="button" class="hist-pill ${active}" data-hist-id="${h.id}" style="--pill-color:${h.color};"><span class="hist-dot" style="background:${h.color};"></span>${h.label}</button>`;
    })
    .join("");
  box.querySelectorAll("[data-hist-id]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const id = Number(btn.dataset.histId);
      if (selectedHistoryIds.has(id)) selectedHistoryIds.delete(id);
      else {
        if (selectedHistoryIds.size >= 3) {
          const first = selectedHistoryIds.values().next().value;
          selectedHistoryIds.delete(first);
        }
        selectedHistoryIds.add(id);
      }
      renderRunHistoryBar();
      drawMcaPlot();
    });
  });
  renderRunHistoryTable();
}

function refreshSampleProjectsDropdown(list, selectRelPath) {
  const sel = $("selProject");
  if (!sel || !Array.isArray(list)) return;
  if (appState) appState.sample_projects = list;
  const cur = selectRelPath || sel.value;
  sel.innerHTML = list.map((p) => `<option value="${p}">${p.split("/").pop()}</option>`).join("");
  if (cur && list.includes(cur)) sel.value = cur;
}

const WIZARD_TEMPLATES = {
  "gamma-spec": {
    name: "Gamma Spectrometer (Cs-137)",
    file: "gamma_spec_cs137",
    scint: "scint.lyso_ce",
    sensor: "hamamatsu.s14160_3050hs",
    particle: "gamma",
    energy_kev: 661.7,
    isoKey: "cs137",
    noteTr: "Cs-137 (661.7 keV + 32 keV Ba-K), LYSO:Ce + Hamamatsu S14160 SiPM.",
    noteEn: "Cs-137 (661.7 keV + 32 keV Ba-K), LYSO:Ce + Hamamatsu S14160 SiPM.",
  },
  "tof-pet": {
    name: "TOF-PET 511 keV Benchmark",
    file: "tof_pet_na22",
    scint: "scint.lyso_ce",
    sensor: "hamamatsu.s14160_3050hs",
    particle: "gamma",
    energy_kev: 511.0,
    isoKey: "na22",
    noteTr: "Na-22 (511 + 1274.5 keV), hızlı LYSO + SiPM zamanlama ve enerji çözünürlüğü.",
    noteEn: "Na-22 (511 + 1274.5 keV), fast LYSO + SiPM timing and energy resolution.",
  },
  "muon-hodoscope": {
    name: "Cosmic Muon Hodoscope (EJ-200 + N2014)",
    file: "cosmic_muon_n2014",
    scint: "scint.ej200",
    sensor: "nnvt.n2014",
    particle: "mu-",
    energy_kev: 3000000.0, // 3 GeV: PDG cos²θ-characteristic energy (mean at ground ≈ 4 GeV)
    isoKey: "muon",
    noteTr: "Plastik EJ-200 + EC-kalibreli NNVT N2014 PMT (otomatik 1000 V HV).",
    noteEn: "Plastic EJ-200 + EC-calibrated NNVT N2014 PMT (auto 1000 V HV).",
  },
  "semi-czt": {
    name: "Low-Energy X-Ray / Am-241 Study",
    file: "xray_am241_study",
    scint: "scint.lyso_ce",
    sensor: "hamamatsu.s14160_3050hs",
    particle: "gamma",
    energy_kev: 59.5,
    isoKey: "am241",
    noteTr: "Am-241 (59.5 keV) düşük enerjili foton + düşük gürültülü ön-uç.",
    noteEn: "Am-241 (59.5 keV) low-energy photon + low-noise front-end.",
  },
  "shielding": {
    name: "High-Energy Co-60 Shielding Study",
    file: "co60_shielding_study",
    scint: "scint.lyso_ce",
    sensor: "hamamatsu.r9880u_110",
    particle: "gamma",
    energy_kev: 1332.5,
    isoKey: "co60",
    noteTr: "Co-60 (1173.2 & 1332.5 keV) + Hamamatsu R9880U PMT (otomatik 1000 V HV).",
    noteEn: "Co-60 (1173.2 & 1332.5 keV) + Hamamatsu R9880U PMT (auto 1000 V HV).",
  },
};

function updateWizardTemplatePreview() {
  const key = $("selWizTemplate")?.value || "gamma-spec";
  const tpl = WIZARD_TEMPLATES[key] || WIZARD_TEMPLATES["gamma-spec"];
  if ($("inpWizName")) $("inpWizName").value = tpl.name;
  if ($("inpWizFile")) $("inpWizFile").value = tpl.file;
  if ($("wizPreviewNote")) $("wizPreviewNote").textContent = (currentLang === "tr") ? tpl.noteTr : tpl.noteEn;
}

function openWizardModal() {
  updateWizardTemplatePreview();
  $("wizardModal")?.classList.remove("hidden");
}

async function createWizardExperiment() {
  const key = $("selWizTemplate")?.value || "gamma-spec";
  const tpl = WIZARD_TEMPLATES[key] || WIZARD_TEMPLATES["gamma-spec"];
  const base = project || appState?.default_project;
  if (!base) { setAdvisory(t("msgBaseNotLoaded"), "err-text"); return; }
  const np = JSON.parse(JSON.stringify(base));
  np.name = ($("inpWizName")?.value || tpl.name).trim();
  np.description = (currentLang === "tr") ? tpl.noteTr : tpl.noteEn;

  const catIds = new Set((appState?.catalog || []).map((c) => c.id));
  if (catIds.has(tpl.scint)) np.scintillator_component_id = tpl.scint;
  if (catIds.has(tpl.sensor)) np.sensor.component_id = tpl.sensor;
  if (np.source) {
    np.source.particle = tpl.particle;
    np.source.energy_kev = tpl.energy_kev;
    np.source.events = Math.max(500, Number($("inpWizEvents")?.value || 5000));
    if (ISO_FIELD_NAME && tpl.isoKey && ISO_TOKENS[tpl.isoKey]) {
      np.source[ISO_FIELD_NAME] = ISO_TOKENS[tpl.isoKey];
    }
  }
  project = np;
  if (typeof applyNominalSensorBias === "function") applyNominalSensorBias(project.sensor.component_id);

  if ($("chkWizSaveDisk")?.checked) {
    const fname = ($("inpWizFile")?.value || tpl.file).trim();
    try {
      const res = await fetch("/api/save-project", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ filename: fname, project }),
      });
      const d = await res.json();
      if (!res.ok) throw new Error(d.error || "Save failed");
      refreshSampleProjectsDropdown(d.sample_projects, d.rel_path);
    } catch (e) {
      setAdvisory(`${t("msgWizardSaveWarn")}: ${e.message}`, "warn-text");
    }
  }

  $("wizardModal")?.classList.add("hidden");
  
  renderInspector();
  populateSweepParams();
  await runStudy();
}

function openSaveProjectModal() {
  if (!project) return;
  const slug = (project.name || "my_detector_study")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "_")
    .replace(/^_|_$/g, "");
  if ($("inpSaveProjName")) $("inpSaveProjName").value = project.name || "";
  if ($("inpSaveProjFile")) $("inpSaveProjFile").value = slug || "my_detector_study";
  $("saveProjectModal")?.classList.remove("hidden");
}

async function confirmSaveProject() {
  if (!project) return;
  const title = ($("inpSaveProjName")?.value || "").trim();
  const fname = ($("inpSaveProjFile")?.value || "").trim();
  if (!fname) { setAdvisory(t("msgFileNameRequired"), "warn-text"); return; }
  if (title) project.name = title;
  try {
    const res = await fetch("/api/save-project", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ filename: fname, project }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Save failed");
    refreshSampleProjectsDropdown(d.sample_projects, d.rel_path);
    $("saveProjectModal")?.classList.add("hidden");
    sess.source = d.rel_path;
    sessCommit();
    fetch("/api/autosave/clear", { method: "POST" }).catch(() => {});
    sessRefreshRecent();
    setAdvisory(`✓ Kaydedildi: ${d.rel_path} (SHA-256: ${d.sha256})`);
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblSave") })}: ${e.message}`, "err-text");
  }
}

const COMP_SCHEMA = {
  scintillator: [
    ["light_yield_ph_per_mev", "Light Yield (ph/MeV)", 63000],
    ["decay_time_ns", "Decay τ (ns)", 16],
    ["density_g_cm3", "Density (g/cm³)", 5.08],
    ["refractive_index", "Refractive Index n", 1.9],
    ["mu_511kev_per_cm", "μ @ 511 keV (1/cm)", 0.47],
    ["photofraction_511kev", "Photofraction", 0.15],
    ["intrinsic_resolution_sigma", "Intrinsic σ", 0.011],
  ],
  sipm: [
    ["breakdown_v", "V_br (V)", 32.0],
    ["nominal_overvoltage_v", "Nominal V_ov (V)", 6.0],
    ["gain", "Gain", 3.5e6],
    ["peak_pde_or_qe", "Peak PDE (0..1)", 0.63],
    ["num_microcells", "Microcells", 5760],
    ["dark_count_rate_kcps", "DCR @ 293K (kcps)", 450],
    ["dcr_temp_coeff_per_k", "DCR α (1/K)", 0.0525],
    ["tau_rise_ns", "τ_rise (ns)", 0.8],
    ["tau_fall_ns", "τ_fall (ns)", 40.0],
  ],
  pmt: [
    ["nominal_hv_v", "Nominal HV (V)", 1000.0],
    ["gain", "Gain @ Nominal HV", 2.0e6],
    ["hv_exponent", "Dynode Exponent n", 7.8],
    ["peak_pde_or_qe", "Peak QE (0..1)", 0.35],
    ["tts_sigma_ns", "TTS σ (ns)", 0.25],
    ["dark_count_rate_kcps", "DCR (kcps)", 0.05],
    ["tau_rise_ns", "τ_rise (ns)", 0.9],
    ["tau_fall_ns", "τ_fall (ns)", 3.5],
  ],
};

const COMP_PRESETS = {
  labr3: { cat: "scintillator", vendor: "Saint-Gobain", part: "LaBr3:Ce", peak: 380, desc: "BrilLanCe 380 LaBr3:Ce (~3% FWHM @ 662 keV, 16 ns decay)", vals: { light_yield_ph_per_mev: 63000, decay_time_ns: 16, density_g_cm3: 5.08, refractive_index: 1.9, mu_511kev_per_cm: 0.47, photofraction_511kev: 0.15, intrinsic_resolution_sigma: 0.011 } },
  bgo: { cat: "scintillator", vendor: "Epic Crystal", part: "BGO", peak: 480, desc: "High-Z Bi4Ge3O12 (7.13 g/cm³, 40% photofraction @ 511 keV)", vals: { light_yield_ph_per_mev: 8500, decay_time_ns: 300, density_g_cm3: 7.13, refractive_index: 2.15, mu_511kev_per_cm: 0.95, photofraction_511kev: 0.40, intrinsic_resolution_sigma: 0.025 } },
  gagg: { cat: "scintillator", vendor: "Furukawa", part: "GAGG:Ce", peak: 520, desc: "Non-hygroscopic high-yield Gd3Al2Ga3O12:Ce (54,000 ph/MeV)", vals: { light_yield_ph_per_mev: 54000, decay_time_ns: 88, density_g_cm3: 6.63, refractive_index: 1.91, mu_511kev_per_cm: 0.62, photofraction_511kev: 0.26, intrinsic_resolution_sigma: 0.018 } },
  nuvmt: { cat: "sipm", vendor: "FBK", part: "NUV-MT 3x3", peak: 420, desc: "FBK NUV-MT metal-trench SiPM (63% peak PDE, 60 ps SPTR)", vals: { breakdown_v: 32.0, nominal_overvoltage_v: 6.0, gain: 3.5e6, peak_pde_or_qe: 0.63, num_microcells: 5760, dark_count_rate_kcps: 450, dcr_temp_coeff_per_k: 0.0525, tau_rise_ns: 0.8, tau_fall_ns: 40.0 } },
  r9420: { cat: "pmt", vendor: "Hamamatsu", part: "R9420", peak: 400, desc: "8-stage SBA linear-focused 1.5-inch fast timing PMT", vals: { nominal_hv_v: 1000.0, gain: 5.5e5, hv_exponent: 7.2, peak_pde_or_qe: 0.35, tts_sigma_ns: 0.23, dark_count_rate_kcps: 0.03, tau_rise_ns: 1.6, tau_fall_ns: 4.5 } },
};

function renderCompParamFields(cat, overrides = {}) {
  const box = $("compParamFields");
  if (!box) return;
  const fields = COMP_SCHEMA[cat] || COMP_SCHEMA.scintillator;
  box.innerHTML = fields
    .map(([k, lbl, def]) => {
      const val = overrides[k] !== undefined ? overrides[k] : def;
      return `<label><span>${lbl}</span><input type="number" step="any" data-comp-param="${k}" value="${val}" /></label>`;
    })
    .join("");
}

function applyCompPreset(key) {
  const p = COMP_PRESETS[key];
  if (!p) return;
  if ($("selCompCategory")) $("selCompCategory").value = p.cat;
  if ($("inpCompVendor")) $("inpCompVendor").value = p.vendor;
  if ($("inpCompPart")) $("inpCompPart").value = p.part;
  if ($("inpCompPeakNm")) $("inpCompPeakNm").value = p.peak;
  if ($("inpCompDesc")) $("inpCompDesc").value = p.desc;
  renderCompParamFields(p.cat, p.vals);
}

function openAddComponentModal() {
  applyCompPreset("labr3");
  $("addCompModal")?.classList.remove("hidden");
}

async function confirmAddCatalogComponent() {
  const category = $("selCompCategory")?.value || "scintillator";
  const vendor = ($("inpCompVendor")?.value || "").trim();
  const part_number = ($("inpCompPart")?.value || "").trim();
  const description = ($("inpCompDesc")?.value || "").trim();
  const peak_wavelength_nm = Number($("inpCompPeakNm")?.value || 420);
  const parameters = {};
  document.querySelectorAll("#compParamFields [data-comp-param]").forEach((inp) => {
    const v = Number(inp.value);
    if (Number.isFinite(v)) parameters[inp.dataset.compParam] = v;
  });
  try {
    const res = await fetch("/api/catalog/add", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ category, vendor, part_number, description, peak_wavelength_nm, parameters }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Catalog add failed");
    if (appState) appState.catalog = d.catalog;
    if ($("chkCompAssignNow")?.checked && project) {
      if (category === "scintillator") {
        project.scintillator_component_id = d.component_id;
      } else if (category === "sipm" || category === "pmt") {
        project.sensor.component_id = d.component_id;
        if (typeof applyNominalSensorBias === "function") applyNominalSensorBias(d.component_id);
      }
    }
    $("addCompModal")?.classList.add("hidden");
    renderInspector();
    setAdvisory(tf("msgCatalogAdded", { id: d.component_id, path: d.rel_path }));
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblCatalog") })}: ${e.message}`, "err-text");
  }
}


// === Commit Task 2: Real-Time Physics Diagnostics Badge & Drawer ===
let lastPhysicsDiagnostics = null;

function localizeDiagnosticItem(it, diag) {
  if (currentLang !== "tr") return it;
  const titlesTr = {
    bias_mismatch: it.title.includes("V_ov")
      ? "Fotodedektör Beslemesi (V_ov)"
      : it.title.includes("HV")
      ? "Fotodedektör Beslemesi (HV)"
      : "Fotodedektör Beslemesi",
    rail_clipping: "TIA Çıkış Rayı Payı",
    sipm_saturation: it.title.includes("Linearity") ? "Sensör Dinamik Doğrusallığı" : "SiPM Mikrohücre Doyumu",
    pileup_deadtime: "Ölü-Zaman ve Karanlık Yığılma",
    noise_snr: "Taban Gürültüsü vs Fotopik (SNR)",
    spectral_overlap: "Spektral Örtüşme (QE/PDE)",
  };
  const title = titlesTr[it.code] || it.title;
  let message = it.message;
  let recommendation = it.recommendation;

  if (it.code === "bias_mismatch") {
    if (it.severity === "ok") {
      message = it.title.includes("V_ov")
        ? "SiPM aşırı gerilimi (V_ov) önerilen Geiger çalışma penceresinde."
        : "PMT yüksek gerilimi nominal dinod çalışma aralığında.";
    } else if (message.includes("SiPM range")) {
      message = "PMT çok düşük gerilimde (SiPM aralığında) beslenmiş; dinod kazancı çöker.";
      recommendation = "V_bias değerini nominal PMT HV aralığına (tipik 750–1250 V) getirin.";
    } else if (message.includes("exceeds 2500 V")) {
      message = "PMT yüksek gerilimi güvenli 2500 V sınırını aşıyor.";
      recommendation = "V_bias değerini nominal çalışma noktasına düşürün.";
    } else if (message.includes("deviates >35%")) {
      message = "PMT HV değeri nominal çalışma noktasından %35'ten fazla sapıyor.";
      recommendation = "HV platosunu nominal gerilim civarında doğrulayın.";
    } else if (message.includes("PMT HV range")) {
      message = "SiPM, PMT yüksek gerilim aralığında beslenmiş (hasar riski).";
      recommendation = "V_bias değerini V_br + nominal V_ov değerine indirin.";
    } else if (message.includes("below breakdown")) {
      message = "SiPM gerilimi kırılma geriliminin (V_br) altında; Geiger çığı oluşmaz.";
      recommendation = "V_bias değerini V_br + 2–4 V aralığına yükseltin.";
    } else if (message.includes("Excessive SiPM overvoltage")) {
      message = "Aşırı SiPM V_ov (>10 V) karanlık sayım (DCR) ve optik çapraz konuşmayı artırır.";
      recommendation = "Nominal V_ov civarında çalıştırın.";
    }
  } else if (it.code === "rail_clipping") {
    if (it.severity === "ok") {
      message = "Ön-uç yükselteç yeterli ray payı ile doğrusal bölgede çalışıyor.";
    } else if (it.severity === "warning") {
      message = "Yüksek enerjili kuyruk darbeleri yükselteç ray doyumuna yaklaşıyor.";
      recommendation = "Tam doğrusal dinamik aralık için R_f değerini %20–30 düşürün.";
    } else {
      message = "Darbelerin önemli kısmı yükselteç rayında kırpılıyor; fotopik enerjisi ve FWHM bozulur.";
      recommendation = "TIA geri besleme direnci R_f'yi düşürün veya besleme rayını artırın.";
    }
  } else if (it.code === "sipm_saturation" && diag?.sipm_saturation) {
    const s = diag.sipm_saturation;
    const f = (v, d = 1) => Number(v).toFixed(d);
    const thr = `Eşikler (p95 olay): OK < %${f(s.warn_occupancy_pct, 0)} doluluk, uyarı %${f(s.warn_occupancy_pct, 0)}–${f(s.critical_occupancy_pct, 0)}, kritik ≥ %${f(s.critical_occupancy_pct, 0)}.`;
    const corr = s.correction_applied
      ? "Doyum düzeltmesi: uygulandı."
      : "Doyum düzeltmesi: uygulanmadı (motor sonlu mikrohücreyi simüle ediyor; enerji ölçeği darbe yüksekliğine doğrusal).";
    if (it.severity === "ok") {
      message = `SiPM doğrusal aralıkta: p95 olayda yük açığı %${f(s.nonlinearity_pct)}. ${thr}`;
    } else {
      message = `${it.severity === "critical" ? "Şiddetli" : "Orta düzey"} SiPM mikrohücre doyumu: p95 olay (${f(s.p95_pe, 0)} f.e.) ${f(s.n_cells, 0)} hücrenin ${f(s.p95_fired, 0)} tanesini ateşliyor; yükü doğrusal yanıtın %${f(s.nonlinearity_pct)} altında, yüksek enerjili çizgiler sıkışıyor. ${thr} ${corr}`;
      const pitch = s.pitch_um && s.pitch_needed_um ? ` (aynı kalıpta hücre aralığı ${f(s.pitch_um, 0)} → ≤ ${f(s.pitch_needed_um, 0)} µm)` : "";
      recommendation = `%${f(s.warn_occupancy_pct, 0)} doluluğun altına inmek için: (1) daha fazla hücre: ≥ ${f(s.cells_needed, 0)} mikrohücre${pitch}; (2) daha az ışık: algılanan fotonları ×${f(s.light_factor_needed, 2)} ölçekleyin (düşük aşırı gerilim/PDE, optik zayıflatma, düşük LCE); (3) çevrim dışı düzeltme: enerji kalibrasyonundan önce N_pe = −N_hücre·ln(1 − N_ateşlenen/N_hücre).`;
    }
  } else if (it.code === "sipm_saturation") {
    if (message.includes("Non-SiPM")) {
      message = "SiPM dışı fotodedektör: mikrohücre doyumu geçerli değildir.";
    } else if (it.severity === "ok") {
      message = "SiPM doğrusal dinamik aralığında çalışıyor (<%10 mikrohücre doluluğu).";
    } else if (it.severity === "warning") {
      message = "Orta düzey SiPM doyumu (≥%10 doluluk) yüksek enerji çizgilerini sıkıştırır.";
      recommendation = "Çoklu pik kalibrasyonuyla doğrusallığı kontrol edin veya LCE / V_ov değerini düşürün.";
    } else {
      message = "Şiddetli SiPM mikrohücre doyumu (≥%40); darbe yükü enerjiyle doğrusal olmayan şekilde sıkışır.";
      recommendation = "Daha yoğun mikrohücreli (küçük SPAD) SiPM kullanın, LCE'yi azaltın veya doyum düzeltmesi uygulayın.";
    }
  } else if (it.code === "pileup_deadtime") {
    const khz = recommendation.match(/([0-9]+)\s*kHz/) || message.match(/([0-9]+)\s*kHz/);
    if (it.severity === "ok") {
      message = khz
        ? `Düşük karanlık doluluk; %5 ölü-zaman doğrusal hız sınırı ${khz[1]} kHz.`
        : "Düşük karanlık sayım doluluğu; darbe yığılması ihmal edilebilir.";
    } else if (it.severity === "warning") {
      message = "Darbe entegrasyon penceresi içinde orta düzey karanlık sayım (DCR) doluluğu var.";
      recommendation = khz
        ? `Kaynak hızını ${khz[1]} kHz altında tutun (%5 ölü-zaman bütçesi) veya sensörü soğutun.`
        : "Sensörü soğutun (T_op düşürün) veya daha hızlı şekillendirme penceresi kullanın.";
    } else {
      message = "Yüksek karanlık sayım (DCR) darbe penceresinde ciddi yığılmaya yol açıyor.";
      recommendation = "SiPM'i soğutun (T_op düşürün), V_ov azaltın veya daha hızlı sintilatör/pencere seçin.";
    }
  } else if (it.code === "noise_snr") {
    if (it.severity === "ok") {
      message = "Fotopik, elektronik taban gürültüsünün belirgin şekilde üzerinde.";
    } else if (it.severity === "warning") {
      message = "Sınırlı sinyal/gürültü payı (SNR < 15) elektronik çözünürlük katkısını artırır.";
      recommendation = "TIA bant genişliğini daraltın veya ray payını koruyarak R_f değerini artırın.";
    } else {
      message = "Fotopik genliği elektronik/karanlık taban gürültüsüne çok yakın (SNR < 5).";
      recommendation = "TIA kazancını (R_f), sensör kazancını/HV'yi veya optik LCE'yi artırın.";
    }
  } else if (it.code === "spectral_overlap") {
    if (it.severity === "ok") {
      message = "Sintilatör ışıma spektrumu ile sensör QE/PDE eğrisi uyumlu.";
    } else if (it.severity === "warning") {
      message = "Orta düzey optik/spektral örtüşme foton istatistiğini sınırlar.";
      recommendation = "Kristal ışıma tepesine daha uygun yüksek PDE'li SiPM veya SBA/Bialkali PMT değerlendirin.";
    } else {
      message = "Sintilatör ışıması ile sensör QE/PDE eğrisi arasında çok düşük spektral örtüşme.";
      recommendation = "Fotodedektör duyarlılık tepesini (UV/Mavi/Yeşil) sintilatör dalga boyuyla eşleştirin.";
    }
  }
  return { ...it, title, message, recommendation };
}

function drawLabScanPlaceholder() {
  const canvas = $("canvasLabScan");
  if (!canvas) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);
  ctx.strokeStyle = "rgba(71, 85, 105, 0.5)";
  ctx.strokeRect(12, 12, Math.max(10, w - 24), Math.max(10, h - 24));
  ctx.fillStyle = "#94a3b8";
  ctx.font = "12px monospace";
  ctx.textAlign = "center";
  ctx.fillText(
    currentLang === "tr"
      ? "▶ Analiz Et (EC), Demo HV veya Demo Eşik ile grafiği çizdirin"
      : "Click ▶ Analyze (EC), Demo HV, or Demo Thresh to plot scan",
    w * 0.5,
    h * 0.5
  );
  ctx.textAlign = "left";
}

function renderPhysicsDiagnostics(diag) {
  lastPhysicsDiagnostics = diag;
  const badge = $("btnDiagBadge");
  const body = $("diagDrawerBody");
  if (!badge || !body) return;
  if (!diag || !Array.isArray(diag.items) || diag.items.length === 0) {
    badge.classList.add("hidden");
    return;
  }
  badge.classList.remove("hidden", "diag-ok", "diag-warn", "diag-crit");
  const issues = (diag.critical_count || 0) + (diag.warning_count || 0);
  if (diag.overall_status === "critical") {
    badge.classList.add("diag-crit");
    badge.textContent = currentLang === "tr"
      ? `🩺 Fizik Denetimi: ${diag.critical_count} Kritik${diag.warning_count ? `, ${diag.warning_count} Uyarı` : ""}`
      : `🩺 Physics Check: ${diag.critical_count} Critical${diag.warning_count ? `, ${diag.warning_count} Warn` : ""}`;
  } else if (diag.overall_status === "warning") {
    badge.classList.add("diag-warn");
    badge.textContent = currentLang === "tr"
      ? `🩺 Fizik Denetimi: ${issues} Uyarı`
      : `🩺 Physics Check: ${issues} Warning${issues > 1 ? "s" : ""}`;
  } else {
    badge.classList.add("diag-ok");
    badge.textContent = t("diagBadgeOk");
  }

  const iconFor = (s) => (s === "critical" ? "🔴" : s === "warning" ? "🟠" : "🟢");
  body.innerHTML = diag.items
    .map((raw) => {
      const it = localizeDiagnosticItem(raw, diag);
      return `
      <div class="diag-item sev-${it.severity}">
        <div class="diag-item-top">
          <strong>${iconFor(it.severity)} ${it.title}</strong>
          <span class="muted" style="font-family:monospace;">${it.measured}</span>
        </div>
        <div style="margin-top:3px; color:var(--text-sub);">${it.message}</div>
        ${it.severity !== "ok" ? `<div class="diag-rec"><b>${t("diagRecPrefix")}</b> ${it.recommendation}</div>` : ""}
      </div>`;
    })
    .join("");
}


// === Commit Task 3: Run History A/B/C Comparison Table + Lab HV Plateau / Threshold Scan (EC) ===
let lastLabScanReport = null;

function getComparedRuns() {
  const sel = runHistory.filter((h) => selectedHistoryIds.has(h.id));
  return sel.length > 0 ? sel : runHistory.slice(-3);
}

function renderRunHistoryTable() {
  const wrap = $("mcaHistoryTableWrap");
  const box = $("mcaHistoryTable");
  if (!wrap || !box || wrap.classList.contains("hidden")) return;
  const rows = getComparedRuns();
  if (rows.length === 0) {
    box.innerHTML = `<div class="small muted">${currentLang === "tr" ? "Karşılaştırılacak koşu yok." : "No runs recorded yet."}</div>`;
    return;
  }
  const head = currentLang === "tr"
    ? ["Koşu", "Dedektör", "Kaynak", "Fotopik", "FWHM (%)", "LCE / Verim", "SNR", "Zırhlama"]
    : ["Run", "Detector", "Source", "Photopeak", "FWHM (%)", "LCE / Eff", "SNR", "Shielding"];
  box.innerHTML = `<table class="hist-table">
    <thead><tr>${head.map((h) => `<th>${h}</th>`).join("")}</tr></thead>
    <tbody>
      ${rows.map((r) => `<tr>
        <td><span class="hist-dot" style="background:${r.color}; margin-right:5px;"></span>#${r.id}</td>
        <td>${r.detector || r.label}</td>
        <td>${r.isotope || "—"}</td>
        <td>${r.peakMv != null ? r.peakMv.toFixed(1) + " mV" : "—"}${r.peakKev != null ? ` (${r.peakKev.toFixed(1)} keV)` : ""}</td>
        <td>${r.fwhmPct != null ? r.fwhmPct.toFixed(2) + "%" : "—"}</td>
        <td>${r.lcePct != null ? r.lcePct.toFixed(0) + "%" : "—"} / ${r.effPct != null ? r.effPct.toFixed(1) + "%" : "—"}</td>
        <td>${r.snr != null ? r.snr.toFixed(0) : "—"}</td>
        <td>${r.shieldingText || "None"}</td>
      </tr>`).join("")}
    </tbody>
  </table>`;
}

function triggerTextDownload(filename, content, mime) {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function exportRunHistoryCsv() {
  const rows = getComparedRuns();
  if (!rows.length) { setAdvisory(t("msgNoRunsExport"), "warn-text"); return; }
  const lines = ["run_id,detector,source,photopeak_mv,photopeak_kev,fwhm_pct,lce_pct,detected_eff_pct,snr,shielding"];
  for (const r of rows) {
    lines.push([
      r.id,
      `"${(r.detector || r.label).replace(/"/g, '""')}"`,
      `"${(r.isotope || "").replace(/"/g, '""')}"`,
      r.peakMv != null ? r.peakMv.toFixed(2) : "",
      r.peakKev != null ? r.peakKev.toFixed(2) : "",
      r.fwhmPct != null ? r.fwhmPct.toFixed(3) : "",
      r.lcePct != null ? r.lcePct.toFixed(1) : "",
      r.effPct != null ? r.effPct.toFixed(2) : "",
      r.snr != null ? r.snr.toFixed(1) : "",
      `"${(r.shieldingText || "None").replace(/"/g, '""')}"`,
    ].join(","));
  }
  triggerTextDownload("detforge_run_comparison.csv", lines.join("\n") + "\n", "text/csv;charset=utf-8");
  setAdvisory(`✓ ${tf("msgExportedCsv", { n: rows.length })}`);
}

function exportRunHistoryLatex() {
  const rows = getComparedRuns();
  if (!rows.length) { setAdvisory(t("msgNoRunsExport"), "warn-text"); return; }
  const esc = (s) => String(s || "").replace(/_/g, "\\_").replace(/%/g, "\\%");
  const body = rows.map((r) => {
    const pk = r.peakKev != null ? `${r.peakMv.toFixed(1)} mV (${r.peakKev.toFixed(1)} keV)` : `${(r.peakMv || 0).toFixed(1)} mV`;
    const fw = r.fwhmPct != null ? `${r.fwhmPct.toFixed(2)}\\%` : "--";
    const le = `${(r.lcePct || 0).toFixed(0)}\\% / ${(r.effPct || 0).toFixed(1)}\\%`;
    return `\\#${r.id} & ${esc(r.detector || r.label)} & ${esc(pk)} & ${fw} & ${le} & ${(r.snr || 0).toFixed(0)} & ${esc(r.shieldingText || "None")} \\\\`;
  }).join("\n");
  const tex = `% Auto-generated by DetForge Studio Run History Comparison
\\begin{table}[htbp]
\\centering
\\caption{Detector Configuration A/B/C Comparison}
\\begin{tabular}{llllrrl}
\\toprule
Run & Detector & Photopeak & FWHM & LCE / Eff. & SNR & Shielding \\\\
\\midrule
${body}
\\bottomrule
\\end{tabular}
\\end{table}
`;
  if (navigator.clipboard?.writeText) {
    navigator.clipboard.writeText(tex).catch(() => {});
  }
  triggerTextDownload("detforge_run_comparison.tex", tex, "application/x-tex;charset=utf-8");
  setAdvisory(`✓ ${tf("msgExportedTex", { n: rows.length })}`);
}

const DEMO_HV_PLATEAU_CSV = `# HV_V, rate_hz, err_hz (Demo PMT/Scintillator HV Plateau Scan - EC)
650, 3.0, 1.0
700, 14.0, 2.0
750, 160.0, 9.0
800, 710.0, 16.0
850, 995.0, 18.0
900, 1012.0, 18.0
950, 1026.0, 18.0
1000, 1042.0, 18.0
1050, 1058.0, 19.0
1100, 1076.0, 19.0
1150, 1098.0, 20.0
1200, 1540.0, 28.0
1250, 2820.0, 45.0
1300, 5600.0, 75.0`;

const DEMO_THRESHOLD_CSV = `# threshold_mV, rate_hz (Demo Integral Discriminator Threshold Scan - EC)
10, 3150
20, 2180
30, 1690
40, 1445
50, 1320
60, 1260
80, 1218
100, 1205
120, 1188
140, 1140
160, 980
170, 810
180, 600
190, 395
200, 230
220, 85
240, 28
260, 10
280, 4`;

function loadLabScanDemo(mode) {
  if ($("selLabScanMode")) $("selLabScanMode").value = mode;
  if ($("txtLabScanCsv")) {
    $("txtLabScanCsv").value = mode === "hv-plateau" ? DEMO_HV_PLATEAU_CSV : DEMO_THRESHOLD_CSV;
  }
  runLabScanUi();
}

async function uploadLabScanCsvFile(e) {
  const file = e.target?.files?.[0];
  if (!file) return;
  const text = await file.text();
  if ($("txtLabScanCsv")) $("txtLabScanCsv").value = text;
  await runLabScanUi();
}

async function runLabScanUi() {
  const mode = $("selLabScanMode")?.value || "hv-plateau";
  const csvText = ($("txtLabScanCsv")?.value || "").trim();
  if (!csvText) {
    loadLabScanDemo(mode);
    return;
  }
  try {
    const res = await fetch("/api/calib-lab-scan", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ mode, csv_text: csvText, points: [] }),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Lab scan failed");
    lastLabScanReport = d;
    renderLabScanReport(d);
    setAdvisory(`✓ ${d.summary}`);
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblLabScan") })}: ${e.message}`, "err-text");
  }
}

function renderLabScanReport(rep) {
  const mEl = $("labScanMetrics");
  const applyBtn = $("btnApplyLabHv");
  if (!mEl) return;
  if (rep.mode === "hv-plateau") {
    applyBtn?.classList.remove("hidden");
    mEl.innerHTML = `
      <div class="metric-card"><span>${currentLang === "tr" ? "Kanıt Sınıfı" : "Evidence Class"}</span><strong>${rep.evidence_class}</strong><small>${rep.points_used} ${currentLang === "tr" ? "lab noktası" : "lab points"}</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "HV Plato Penceresi" : "HV Plateau Window"}</span><strong>${rep.plateau_start_v.toFixed(0)}–${rep.plateau_end_v.toFixed(0)} V</strong><small>${currentLang === "tr" ? "Genişlik" : "Width"}: ${rep.plateau_width_v.toFixed(0)} V</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Önerilen V_op" : "Recommended V_op"}</span><strong>${rep.recommended_hv_v.toFixed(0)} V</strong><small>${currentLang === "tr" ? "Ort." : "Mean"}: ${rep.plateau_mean_rate_hz.toFixed(1)} Hz</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Plato Eğimi" : "Plateau Slope"}</span><strong>${rep.plateau_slope_pct_per_100v.toFixed(2)} %/100V</strong><small>${currentLang === "tr" ? "Doğrusal EKK" : "Linear least-squares"}</small></div>
    `;
  } else {
    applyBtn?.classList.add("hidden");
    mEl.innerHTML = `
      <div class="metric-card"><span>${currentLang === "tr" ? "Kanıt Sınıfı" : "Evidence Class"}</span><strong>${rep.evidence_class}</strong><small>${rep.points_used} ${currentLang === "tr" ? "lab noktası" : "lab points"}</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Gürültü Vadisi V_th" : "Noise Valley V_th"}</span><strong>${rep.noise_cutoff_mv.toFixed(1)} mV</strong><small>${currentLang === "tr" ? "Min -dR/dV kesimi" : "Min -dR/dV cutoff"}</small></div>
      <div class="metric-card"><span>${currentLang === "tr" ? "Diferansiyel Pik" : "Differential Peak"}</span><strong>${rep.signal_peak_mv.toFixed(1)} mV</strong><small>Max -dR/dV: ${rep.signal_peak_deriv.toFixed(2)} Hz/mV</small></div>
    `;
  }
  drawLabScanPlot(rep);
}

function applyRecommendedLabHv() {
  if (!lastLabScanReport || lastLabScanReport.recommended_hv_v == null || !project) return;
  const v = lastLabScanReport.recommended_hv_v.toFixed(1);
  if (project.parameters?.V_bias) {
    project.parameters.V_bias.expr = v;
  } else if (project.sensor) {
    project.sensor.bias_v = v;
  }
  renderInspector();
  setAdvisory(`✓ ${tf("msgPlateauApplied", { v })}`);
}

function drawLabScanPlot(rep) {
  const canvas = $("canvasLabScan");
  if (!canvas || !rep?.sorted_points?.length) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 52, right: 48, top: 18, bottom: 30 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);

  const pts = rep.sorted_points;
  const xMin = pts[0].x;
  const xMax = Math.max(xMin + 1, pts[pts.length - 1].x);
  const yMax = Math.max(1, ...pts.map((p) => p.rate_hz + (p.err_hz || 0))) * 1.12;
  const mx = (x) => pad.left + ((x - xMin) / (xMax - xMin)) * plotW;
  const my = (y) => pad.top + plotH - (Math.max(0, y) / yMax) * plotH;

  // Grid & axes
  ctx.strokeStyle = "rgba(148, 163, 184, 0.16)";
  ctx.lineWidth = 1;
  for (let i = 0; i <= 4; i++) {
    const gy = pad.top + (plotH * i) / 4;
    ctx.beginPath(); ctx.moveTo(pad.left, gy); ctx.lineTo(pad.left + plotW, gy); ctx.stroke();
    ctx.fillStyle = "#94a3b8";
    ctx.font = "10px monospace";
    ctx.fillText(((yMax * (4 - i)) / 4).toFixed(0), 6, gy + 3);
  }
  ctx.strokeStyle = "#475569";
  ctx.strokeRect(pad.left, pad.top, plotW, plotH);

  // Shaded HV plateau region & recommended operating line
  if (rep.mode === "hv-plateau" && rep.plateau_start_v != null && rep.plateau_end_v != null) {
    const x1 = mx(rep.plateau_start_v);
    const x2 = mx(rep.plateau_end_v);
    ctx.fillStyle = "rgba(16, 185, 129, 0.15)";
    ctx.fillRect(x1, pad.top, Math.max(2, x2 - x1), plotH);
    if (rep.plateau_fit_line?.length === 2) {
      ctx.strokeStyle = "#10b981";
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(mx(rep.plateau_fit_line[0][0]), my(rep.plateau_fit_line[0][1]));
      ctx.lineTo(mx(rep.plateau_fit_line[1][0]), my(rep.plateau_fit_line[1][1]));
      ctx.stroke();
    }
    if (rep.recommended_hv_v != null) {
      const xo = mx(rep.recommended_hv_v);
      ctx.save();
      ctx.strokeStyle = "#facc15";
      ctx.setLineDash([4, 3]);
      ctx.beginPath(); ctx.moveTo(xo, pad.top); ctx.lineTo(xo, pad.top + plotH); ctx.stroke();
      ctx.restore();
      ctx.fillStyle = "#facc15";
      ctx.font = "10px monospace";
      ctx.fillText(`V_op=${rep.recommended_hv_v.toFixed(0)}V`, Math.min(xo + 4, w - 95), pad.top + 12);
    }
  }

  // Differential curve (-dR/dV) for threshold scan
  if (rep.mode === "threshold-scan" && rep.derivative_curve?.length) {
    const dMax = Math.max(1e-6, ...rep.derivative_curve.map((p) => p[1])) * 1.15;
    const mdy = (d) => pad.top + plotH - (Math.max(0, d) / dMax) * plotH;
    ctx.strokeStyle = "#f59e0b";
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    rep.derivative_curve.forEach(([x, d], i) => {
      if (i === 0) ctx.moveTo(mx(x), mdy(d)); else ctx.lineTo(mx(x), mdy(d));
    });
    ctx.stroke();
    if (rep.signal_peak_mv != null) {
      const xp = mx(rep.signal_peak_mv);
      ctx.save();
      ctx.strokeStyle = "#fbbf24";
      ctx.setLineDash([4, 3]);
      ctx.beginPath(); ctx.moveTo(xp, pad.top); ctx.lineTo(xp, pad.top + plotH); ctx.stroke();
      ctx.restore();
      ctx.fillStyle = "#fbbf24";
      ctx.font = "10px monospace";
      ctx.fillText(`Peak ${rep.signal_peak_mv.toFixed(0)}mV`, Math.min(xp + 4, w - 90), pad.top + 12);
    }
  }

  // Measured integral/rate points + error bars
  ctx.strokeStyle = "#38bdf8";
  ctx.lineWidth = 1.6;
  ctx.beginPath();
  pts.forEach((p, i) => {
    if (i === 0) ctx.moveTo(mx(p.x), my(p.rate_hz)); else ctx.lineTo(mx(p.x), my(p.rate_hz));
  });
  ctx.stroke();
  ctx.fillStyle = "#38bdf8";
  for (const p of pts) {
    const px = mx(p.x), py = my(p.rate_hz);
    if (p.err_hz && p.err_hz > 0) {
      ctx.strokeStyle = "rgba(56, 189, 248, 0.7)";
      ctx.beginPath();
      ctx.moveTo(px, my(p.rate_hz - p.err_hz));
      ctx.lineTo(px, my(p.rate_hz + p.err_hz));
      ctx.stroke();
    }
    ctx.beginPath(); ctx.arc(px, py, 2.8, 0, Math.PI * 2); ctx.fill();
  }

  // X ticks
  ctx.fillStyle = "#94a3b8";
  ctx.font = "10px monospace";
  for (let i = 0; i <= 4; i++) {
    const xv = xMin + ((xMax - xMin) * i) / 4;
    ctx.fillText(xv.toFixed(0), mx(xv) - 12, pad.top + plotH + 14);
  }
  ctx.fillText(rep.mode === "hv-plateau" ? "HV [V]" : "V_th [mV]", pad.left + plotW * 0.45, h - 4);
}

// === v1.1 Task 2: High-Rate Dead-Time (Paralyzable / Non-Paralyzable) & Stochastic Pulse Pile-Up ===
function formatRateHz(hz) {
  const v = Number(hz || 0);
  if (v >= 1e6) return `${(v / 1e6).toFixed(2)} MHz`;
  if (v >= 1e3) return `${(v / 1e3).toFixed(2)} kHz`;
  return `${v.toFixed(1)} Hz`;
}

function syncDeadTimeUiFromProject() {
  if (!project?.source) return;
  if ($("selMcaDtModel")) $("selMcaDtModel").value = project.source.dead_time_model || "none";
  if ($("inpMcaDtActMbq")) {
    $("inpMcaDtActMbq").value = project.source.activity_bq != null ? String(Number((project.source.activity_bq / 1e6).toFixed(4))) : "";
  }
  if ($("inpMcaDtDistMm")) {
    $("inpMcaDtDistMm").value = project.source.distance_mm != null ? String(project.source.distance_mm) : "25";
  }
  if ($("inpMcaDtTauNs")) {
    $("inpMcaDtTauNs").value = project.source.dead_time_ns != null ? String(project.source.dead_time_ns) : "";
  }
}

async function applyDeadTimeFromMcaPanel() {
  if (!project?.source) return;
  const model = $("selMcaDtModel")?.value || "none";
  const actMbq = parseFloat($("inpMcaDtActMbq")?.value || "");
  const distMm = parseFloat($("inpMcaDtDistMm")?.value || "");
  const tauNs = parseFloat($("inpMcaDtTauNs")?.value || "");

  project.source.dead_time_model = model;
  if (Number.isFinite(actMbq) && actMbq > 0) {
    project.source.activity_bq = actMbq * 1e6;
  } else if (model !== "none") {
    project.source.activity_bq = 10.0e6;
    if ($("inpMcaDtActMbq")) $("inpMcaDtActMbq").value = "10";
  } else {
    delete project.source.activity_bq;
  }
  if (Number.isFinite(distMm) && distMm > 0) project.source.distance_mm = distMm;
  else delete project.source.distance_mm;
  if (Number.isFinite(tauNs) && tauNs > 0) project.source.dead_time_ns = tauNs;
  else delete project.source.dead_time_ns;

  if (selectedNode === "source") renderInspector();
  await runStudy();
}

function drawDeadTimePlot() {
  const dt = lastRun?.report?.analysis?.dead_time;
  const mEl = $("mcaDeadTimeMetrics");
  const canvas = $("canvasDeadTime");
  if (!dt || !canvas) return;

  if (mEl) {
    const obsHz = dt.model === "none" ? dt.mc_observed_rate_hz : dt.analytic_observed_rate_hz;
    mEl.innerHTML = `
      <div class="metric-card"><span>${t("metricDtTrueObs")}</span><strong>${formatRateHz(dt.true_rate_hz)} → ${formatRateHz(obsHz)}</strong><small>${dt.model} · d=${dt.distance_mm.toFixed(0)} mm (Ω/4π=${(dt.solid_angle_fraction * 100).toFixed(2)}%)</small></div>
      <div class="metric-card"><span>${t("metricDtLoss")}</span><strong>${dt.dead_time_loss_pct.toFixed(2)}%</strong><small>τ = ${dt.dead_time_ns.toFixed(0)} ns · Lost: ${dt.rejected_dead_events}/${dt.input_events}</small></div>
      <div class="metric-card"><span>${t("metricDtPileup")}</span><strong>${dt.pileup_probability_pct.toFixed(2)}%</strong><small>τ_p = ${dt.pileup_resolving_ns.toFixed(0)} ns · Summed: ${dt.pileup_events}</small></div>
      <div class="metric-card"><span>${t("metricDtLimits")}</span><strong>${formatRateHz(dt.non_paralyzable_asymptote_hz)} / ${formatRateHz(dt.paralyzable_max_observed_rate_hz)}</strong><small>n_peak = 1/τ = ${formatRateHz(dt.paralyzable_peak_true_rate_hz)}</small></div>
    `;
  }

  const curve = dt.curve || [];
  if (curve.length < 2) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 58, right: 50, top: 18, bottom: 28 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);
  drawGrid(ctx, pad, plotW, plotH);

  const nMax = Math.max(1e3, curve[curve.length - 1].true_rate_hz);
  const mMax = Math.max(
    1e3,
    dt.non_paralyzable_asymptote_hz * 1.08,
    ...curve.map((p) => Math.max(p.non_paralyzable_hz, p.paralyzable_hz))
  );
  const mx = (n) => pad.left + (Math.min(nMax, Math.max(0, n)) / nMax) * plotW;
  const myRate = (m) => pad.top + plotH - (Math.min(mMax, Math.max(0, m)) / mMax) * plotH;
  const myPct = (pct) => pad.top + plotH - (Math.min(100, Math.max(0, pct)) / 100) * plotH;

  // Ideal m = n reference line
  ctx.save();
  ctx.strokeStyle = "rgba(148, 163, 184, 0.35)";
  ctx.setLineDash([4, 4]);
  ctx.beginPath();
  ctx.moveTo(mx(0), myRate(0));
  const nDiag = Math.min(nMax, mMax);
  ctx.lineTo(mx(nDiag), myRate(nDiag));
  ctx.stroke();
  ctx.restore();

  // Paralyzable turnover vertical guide n = 1/tau
  if (dt.paralyzable_peak_true_rate_hz <= nMax) {
    const xPeak = mx(dt.paralyzable_peak_true_rate_hz);
    ctx.save();
    ctx.strokeStyle = "rgba(245, 158, 11, 0.4)";
    ctx.setLineDash([3, 3]);
    ctx.beginPath();
    ctx.moveTo(xPeak, pad.top);
    ctx.lineTo(xPeak, pad.top + plotH);
    ctx.stroke();
    ctx.fillStyle = "#fbbf24";
    ctx.font = "10px monospace";
    ctx.fillText("n=1/τ", Math.min(xPeak + 4, pad.left + plotW - 38), pad.top + 11);
    ctx.restore();
  }

  // Non-paralyzable curve m = n / (1 + n*tau)
  ctx.strokeStyle = "#38bdf8";
  ctx.lineWidth = dt.model === "non-paralyzable" ? 2.4 : 1.7;
  ctx.beginPath();
  curve.forEach((p, i) => {
    const x = mx(p.true_rate_hz), y = myRate(p.non_paralyzable_hz);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  // Paralyzable curve m = n * exp(-n*tau)
  ctx.strokeStyle = "#f59e0b";
  ctx.lineWidth = dt.model === "paralyzable" ? 2.4 : 1.7;
  ctx.beginPath();
  curve.forEach((p, i) => {
    const x = mx(p.true_rate_hz), y = myRate(p.paralyzable_hz);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();

  // Dead-time loss % curve on right axis
  ctx.save();
  ctx.strokeStyle = "#f472b6";
  ctx.lineWidth = 1.6;
  ctx.setLineDash([5, 3]);
  ctx.beginPath();
  curve.forEach((p, i) => {
    const loss = dt.model === "paralyzable" ? p.loss_paralyzable_pct : p.loss_non_paralyzable_pct;
    const x = mx(p.true_rate_hz), y = myPct(loss);
    if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
  });
  ctx.stroke();
  ctx.restore();

  // Current operating point marker (n, m)
  if (dt.true_rate_hz > 0) {
    const obsHz = dt.model === "none" ? dt.mc_observed_rate_hz : dt.analytic_observed_rate_hz;
    const ox = mx(dt.true_rate_hz);
    const oy = myRate(obsHz);
    ctx.fillStyle = "#4ade80";
    ctx.beginPath();
    ctx.arc(ox, oy, 5.0, 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = "#0f172a";
    ctx.lineWidth = 1.5;
    ctx.stroke();
  }

  // Axes labels (kHz / MHz)
  const useMhz = nMax >= 2e6 || mMax >= 2e6;
  const scaleDiv = useMhz ? 1e6 : 1e3;
  const unitStr = useMhz ? "MHz" : "kHz";
  drawNiceYAxis(ctx, pad, plotW, plotH, 0, mMax / scaleDiv, `m [${unitStr}]`, 4, "#7dd3fc");
  drawNiceXAxis(ctx, pad, plotW, plotH, 0, nMax / scaleDiv, `True Rate n [${unitStr}]`, 6);

  ctx.save();
  ctx.font = "10px monospace";
  ctx.fillStyle = "#f472b6";
  ctx.textAlign = "left";
  for (const pct of [0, 50, 100]) {
    ctx.fillText(`${pct}%`, pad.left + plotW + 5, myPct(pct) + 3);
  }
  ctx.restore();
  drawWatermark(ctx, w, h);
}

// === v1.1 Task 3: Multi-Isotope Spectroscopy Toolkit (Background Subtraction, Calibration, ROI & Currie MDA) ===
function mvToCalibratedKev(mv, an) {
  const cal = lastSpecAnalyze?.calibration;
  if (cal) {
    return cal.a0_kev + cal.a1_kev_per_mv * mv + cal.a2_kev_per_mv2 * mv * mv;
  }
  const scale = (an?.energy_scale_kev_per_mv > 0) ? an.energy_scale_kev_per_mv : 1.0;
  return mv * scale;
}

function storeCurrentMcaAsBackground() {
  const mca = lastRun?.report?.analysis?.mca;
  if (!mca?.counts?.length) {
    setAdvisory(currentLang === "tr" ? "Önce arkaplan olarak saklanacak bir MCA koşusu çalıştırın." : "Run an MCA study first to store as Background.", "warn-text");
    return;
  }
  storedBackgroundMca = {
    x_mv: [...mca.bin_centers_mv],
    counts: mca.counts.map(Number),
    total: mca.total_counts,
    name: project?.name || "Background",
  };
  if ($("lblStoredBgInfo")) {
    $("lblStoredBgInfo").textContent = `Bg: ${storedBackgroundMca.total} cnt`;
  }
  $("btnClearBgRun")?.classList.remove("hidden");
  setAdvisory(currentLang === "tr"
    ? `✓ Aktif spektrum (${storedBackgroundMca.total} sayım) Arkaplan olarak saklandı.`
    : `✓ Stored active spectrum (${storedBackgroundMca.total} counts) as Background.`);
}

function clearStoredMcaBackground() {
  storedBackgroundMca = null;
  if ($("lblStoredBgInfo")) $("lblStoredBgInfo").textContent = "—";
  $("btnClearBgRun")?.classList.add("hidden");
  if (lastSpecAnalyze) runSpectroscopyAnalyzeUi();
}

function autoPickSpectroscopyPeaks() {
  const an = lastRun?.report?.analysis;
  const mca = an?.mca;
  if (!mca?.counts?.length) return;
  const markers = (an.spectral_markers || []).filter((m) => m.kind === "photopeak");
  const pairs = [];
  const bw = Math.max(1e-6, mca.bin_width_mv || 10);
  for (const mk of markers) {
    // Refine centroid around marker position_mv within +-2.5 bins
    let bestIdx = -1;
    let bestCnt = -1;
    for (let i = 0; i < mca.bin_centers_mv.length; i++) {
      if (Math.abs(mca.bin_centers_mv[i] - mk.position_mv) <= 2.6 * bw) {
        if (mca.counts[i] > bestCnt) {
          bestCnt = mca.counts[i];
          bestIdx = i;
        }
      }
    }
    if (bestIdx >= 0 && bestCnt > 0) {
      const i0 = Math.max(0, bestIdx - 1), i1 = Math.min(mca.counts.length - 1, bestIdx + 1);
      let sw = 0, sx = 0;
      for (let k = i0; k <= i1; k++) { sw += mca.counts[k]; sx += mca.counts[k] * mca.bin_centers_mv[k]; }
      const vRef = sw > 0 ? (sx / sw) : mca.bin_centers_mv[bestIdx];
      pairs.push(`${vRef.toFixed(2)}:${mk.energy_kev.toFixed(2)}`);
    }
  }
  if (pairs.length > 0 && $("inpSpecCalibPeaks")) {
    $("inpSpecCalibPeaks").value = pairs.join(", ");
    if ($("selSpecCalibOrder")) {
      $("selSpecCalibOrder").value = pairs.length >= 3 ? "quadratic" : "linear";
    }
    // calibrated axis: let the server place the ROI on the photopeak (±1.25 FWHM)
    if ($("inpSpecRoiLow")) $("inpSpecRoiLow").value = "";
    if ($("inpSpecRoiHigh")) $("inpSpecRoiHigh").value = "";
  }
  runSpectroscopyAnalyzeUi();
}

function parseCalibrationPeaksInput(raw) {
  const out = [];
  for (const tok of String(raw || "").split(/[,;]+/)) {
    const s = tok.trim();
    if (!s) continue;
    const parts = s.split(/[:=\s]+/).map(Number).filter(Number.isFinite);
    if (parts.length >= 2 && parts[1] > 0) {
      out.push({ x_mv: parts[0], energy_kev: parts[1] });
    }
  }
  return out;
}

function renderSpectroscopyMetrics(d) {
  const mEl = $("specAnalyzeMetrics");
  if (!mEl || !d) return;
  const cards = [];
  if (d.background) {
    const b = d.background;
    cards.push(`<div class="metric-card"><span>${currentLang === "tr" ? "Net Arkaplan Çıkarma" : "Net Bg Subtracted"}</span><strong>${b.total_net_counts.toFixed(1)} ± ${b.total_net_sigma.toFixed(1)}</strong><small>α=${b.alpha.toFixed(2)} · Gross ${b.total_gross_counts.toFixed(0)} − αB ${b.total_scaled_bg_counts.toFixed(1)}</small></div>`);
  }
  if (d.calibration) {
    const c = d.calibration;
    const maxRes = Math.max(0, ...(c.residuals_kev || [0]).map(Math.abs));
    cards.push(`<div class="metric-card"><span>${currentLang === "tr" ? "Enerji Kalibrasyonu" : "Energy Calibration"}</span><strong>R² = ${c.r_squared.toFixed(5)}</strong><small>${c.equation} · max|ΔE|=${maxRes.toFixed(2)} keV</small></div>`);
  }
  if (d.roi_mda) {
    const r = d.roi_mda;
    cards.push(`<div class="metric-card"><span>ROI [${r.roi_low_kev.toFixed(1)}–${r.roi_high_kev.toFixed(1)} keV]${d.roi_auto ? ` (${t("roiAutoTag")})` : ""}</span><strong>${r.net_area.toFixed(1)} ± ${r.net_sigma.toFixed(1)}</strong><small>Gross: ${r.gross_counts.toFixed(0)} · Cont Bg: ${r.continuum_bg_counts.toFixed(1)} (${r.roi_bins} ch)</small></div>`);
    const mdaTxt = r.mda_bq != null ? `MDA = ${r.mda_bq.toFixed(3)} Bq` : `L_D = ${r.detection_limit_ld.toFixed(1)} cnt`;
    cards.push(`<div class="metric-card"><span>Currie L_C / L_D &amp; MDA</span><strong>${mdaTxt}</strong><small>L_C=${r.critical_limit_lc.toFixed(1)} · L_D=${r.detection_limit_ld.toFixed(1)} · ${r.signal_detected ? "DETECTED" : "BELOW L_C"}</small></div>`);
  }
  mEl.innerHTML = cards.join("");
}

async function runSpectroscopyAnalyzeUi() {
  const an = lastRun?.report?.analysis;
  const mca = an?.mca;
  if (!mca?.counts?.length) {
    setAdvisory(currentLang === "tr" ? "Önce bir MCA çalışması hesaplayın." : "Run a study first to analyze MCA spectrum.", "warn-text");
    return;
  }
  const peaks = parseCalibrationPeaksInput($("inpSpecCalibPeaks")?.value || "");
  const order = $("selSpecCalibOrder")?.value || "linear";
  // empty ROI fields: the server places the ROI on the photopeak (±1.25 FWHM)
  const roiLoTxt = ($("inpSpecRoiLow")?.value || "").trim();
  const roiHiTxt = ($("inpSpecRoiHigh")?.value || "").trim();
  const roiAuto = !roiLoTxt && !roiHiTxt;
  const roiLo = roiAuto ? 0 : parseFloat(roiLoTxt);
  const roiHi = roiAuto ? 0 : parseFloat(roiHiTxt);
  const eff = parseFloat($("inpSpecEff")?.value || "0.12");
  const liveS = parseFloat($("inpSpecLiveS")?.value || "300");
  const alpha = parseFloat($("inpBgAlpha")?.value || "1.0");

  const onePointScale = peaks.length === 1 && peaks[0].x_mv > 0
    ? peaks[0].energy_kev / peaks[0].x_mv
    : null;
  const effScale = onePointScale
    || (an.energy_scale_kev_per_mv > 0 ? an.energy_scale_kev_per_mv : 1.0);
  const effPeaks = peaks.length >= 2 ? peaks : [];

  const payload = {
    x_mv: mca.bin_centers_mv,
    counts: mca.counts.map(Number),
    bg_counts: storedBackgroundMca ? storedBackgroundMca.counts : [],
    bg_x_mv: storedBackgroundMca ? storedBackgroundMca.x_mv : [],
    bg_alpha: Number.isFinite(alpha) && alpha >= 0 ? alpha : 1.0,
    default_kev_per_mv: effScale,
    calibration_order: order,
    calibration_peaks: effPeaks,
    roi: (roiAuto || (Number.isFinite(roiLo) && Number.isFinite(roiHi) && roiHi > roiLo)) ? {
      auto: roiAuto,
      roi_low: roiLo,
      roi_high: roiHi,
      roi_in_kev: true,
      sideband_bins: 3,
      efficiency: Number.isFinite(eff) && eff > 0 ? eff : null,
      live_time_s: Number.isFinite(liveS) && liveS > 0 ? liveS : null,
      branching_ratio: 1.0,
    } : null,
  };

  try {
    const res = await fetch("/api/spectroscopy-analyze", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const d = await res.json();
    if (!res.ok) throw new Error(d.error || "Spectroscopy analysis failed");
    lastSpecAnalyze = d;
    if (d.calibration && !mcaKevMode) {
      mcaKevMode = true;
      if ($("btnMcaAxisMode")) $("btnMcaAxisMode").textContent = "X: keV";
    }
    renderSpectroscopyMetrics(d);
    renderRunResults();
    setAdvisory(onePointScale
      ? `✓ ${tf("msgSpecOnePoint", { kev: peaks[0].energy_kev.toFixed(1) })} ${d.summary}`
      : `✓ ${d.summary}`);
  } catch (e) {
    setAdvisory(`${tf("errOf", { what: t("lblSpectroscopy") })}: ${e.message}`, "err-text");
  }
}


// === Commit Task 4 (v1.1): Cosmic Muon Scattering Tomography (Highland MCS + PoCA) & Hardware Chain ===
function renderHardwareAndTomography() {
  const hwEl = $("hwReadoutBar");
  const hw = lastCoinc?.hardware_readout;
  if (hwEl) {
    if (hw) {
      hwEl.classList.remove("hidden");
      const fmtR = (r) => (r >= 100 ? r.toFixed(1) : r >= 0.1 ? r.toFixed(3) : r.toExponential(2));
      hwEl.innerHTML = `<div class="small" style="display:flex; flex-wrap:wrap; gap:10px; align-items:center;">
        <strong>🔌 ${currentLang === "tr" ? "Donanım Zinciri (Comp → Stretcher → AND → STM32):" : "Hardware Chain (Comp → Stretcher → AND → STM32):"}</strong>
        <span>τ_stretch = <b>${hw.pulse_stretch_ns.toFixed(1)} ns</b> (eff ±${hw.effective_resolving_window_ns.toFixed(1)} ns)</span>
        <span>AND: <b>${fmtR(hw.and_gate_rate_hz)} Hz</b> (${hw.and_gate_events} ev)</span>
        <span>STM32 (τ=${hw.mcu_capture_latency_us.toFixed(1)} µs): <b>${fmtR(hw.mcu_captured_rate_hz)} Hz</b> · ${currentLang === "tr" ? "Ölü-Zaman Kaybı" : "Dead-Time Loss"}: <b>${hw.mcu_dead_time_loss_pct.toFixed(2)}%</b></span>
      </div>`;
    } else {
      hwEl.classList.add("hidden");
    }
  }

  const panel = $("tomoPanel");
  const mEl = $("tomoMetrics");
  const tomo = lastCoinc?.tomography;
  if (!panel || !mEl) return;
  if (!tomo) {
    panel.classList.add("hidden");
    return;
  }
  panel.classList.remove("hidden");
  const pocaZ = tomo.reconstructed_target_z_mm != null ? `${tomo.reconstructed_target_z_mm >= 0 ? "+" : ""}${tomo.reconstructed_target_z_mm.toFixed(1)} mm` : "—";
  mEl.innerHTML = `
    <div class="metric-card"><span>${currentLang === "tr" ? "Hedef & x/X₀" : "Target & x/X₀"}</span><strong>${tomo.target_material} (${tomo.target_thick_mm.toFixed(0)} mm)</strong><small>Z=${tomo.target_atomic_z.toFixed(1)} · x/X₀=${tomo.x_over_x0.toFixed(2)} (X₀=${tomo.target_radiation_length_mm.toFixed(1)} mm)</small></div>
    <div class="metric-card"><span>PDG Highland θ₀</span><strong>${tomo.analytic_highland_theta0_mrad.toFixed(2)} mrad</strong><small>p_μ = ${(tomo.muon_momentum_mev_c / 1000).toFixed(1)} GeV/c</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "Ölçülen RMS (θ_x / Uzay)" : "Measured RMS (θ_x / Space)"}</span><strong>${tomo.measured_rms_theta_x_mrad.toFixed(2)} / ${tomo.measured_rms_theta_space_mrad.toFixed(2)} mrad</strong><small>θ_y = ${tomo.measured_rms_theta_y_mrad.toFixed(2)} mrad</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "Rekonstrüksiyon İzleri" : "Reconstructed Tracks"}</span><strong>${tomo.tracks_reconstructed}</strong><small>4-plane U1·U2·L1·L2</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "PoCA Hedef Merkezi Z" : "PoCA Target Center Z"}</span><strong>${pocaZ}</strong><small>${currentLang === "tr" ? "Gerçek merkez: 0.0 mm" : "True center: 0.0 mm"}</small></div>`;
  initVoxelSliceControls(tomo.voxel_poca);
}

function drawTomographyGeo(ctx, w, h, tomo, g) {
  const [zU1, zU2, zL1, zL2] = tomo.plane_z_positions_mm;
  const zSpan = Math.max(10, zU1 - zL2);
  const padX = 64, padY = 16;
  const cx = w * 0.5;
  const xSpanMm = Math.max(g.det_x_mm * 1.4, 100);
  const mx = (xMm) => cx + (xMm / xSpanMm) * (w - 2 * padX);
  const my = (zMm) => padY + ((zU1 - zMm) / zSpan) * (h - 2 * padY);

  // Target slab at z = 0
  const halfT = tomo.target_thick_mm * 0.5;
  const slabX1 = mx(-g.det_x_mm * 0.42);
  const slabX2 = mx(g.det_x_mm * 0.42);
  const slabY1 = my(halfT);
  const slabY2 = my(-halfT);
  ctx.fillStyle = "rgba(148, 163, 184, 0.28)";
  ctx.strokeStyle = "#cbd5e1";
  ctx.lineWidth = 1.4;
  ctx.fillRect(slabX1, slabY1, slabX2 - slabX1, Math.max(4, slabY2 - slabY1));
  ctx.strokeRect(slabX1, slabY1, slabX2 - slabX1, Math.max(4, slabY2 - slabY1));
  ctx.fillStyle = "#e2e8f0";
  ctx.font = "10px monospace";
  ctx.fillText(`${tomo.target_material} ${tomo.target_thick_mm.toFixed(0)}mm (x/X₀=${tomo.x_over_x0.toFixed(2)})`, slabX2 + 6, 0.5 * (slabY1 + slabY2) + 3);
  if (tomo.voxel_poca?.embedded_material) {
    const [ecx, , ecz] = tomo.voxel_poca.embedded_center_mm;
    const [esx, , esz] = tomo.voxel_poca.embedded_size_mm;
    const ex1 = mx(ecx - 0.5 * esx), ex2 = mx(ecx + 0.5 * esx);
    const ey1 = my(ecz + 0.5 * esz), ey2 = my(ecz - 0.5 * esz);
    ctx.fillStyle = "rgba(244, 63, 94, 0.42)";
    ctx.strokeStyle = "#fb7185";
    ctx.lineWidth = 1.6;
    ctx.fillRect(ex1, ey1, Math.max(4, ex2 - ex1), Math.max(4, ey2 - ey1));
    ctx.strokeRect(ex1, ey1, Math.max(4, ex2 - ex1), Math.max(4, ey2 - ey1));
    ctx.fillStyle = "#fda4af";
    ctx.font = "10px monospace";
    ctx.fillText(tomo.voxel_poca.embedded_material, ex1 + 3, 0.5 * (ey1 + ey2) + 3);
  }

  // 4 tracker planes
  const planes = [["U1", zU1], ["U2", zU2], ["L1", zL1], ["L2", zL2]];
  const px1 = mx(-g.det_x_mm * 0.5);
  const px2 = mx(g.det_x_mm * 0.5);
  for (const [lbl, zp] of planes) {
    const py = my(zp);
    ctx.strokeStyle = "#38bdf8";
    ctx.lineWidth = 3;
    ctx.beginPath(); ctx.moveTo(px1, py); ctx.lineTo(px2, py); ctx.stroke();
    ctx.fillStyle = "#38bdf8";
    ctx.font = "10px monospace";
    ctx.fillText(`${lbl} (${zp.toFixed(0)}mm)`, px1 - 58, py + 3);
  }

  // Sample scattered muon tracks colored by scattering angle
  const tRef = Math.max(1, tomo.analytic_highland_theta0_mrad * 1.6);
  for (const tr of (tomo.sample_tracks_xz || []).slice(0, 32)) {
    const [xu1, zu1, xu2, zu2, xl1, zl1, xl2, zl2, th] = tr;
    const f = Math.min(1, th / tRef);
    ctx.strokeStyle = f > 0.65 ? "rgba(248, 113, 113, 0.72)" : "rgba(250, 204, 21, 0.45)";
    ctx.lineWidth = 1.1;
    ctx.beginPath();
    ctx.moveTo(mx(xu1), my(zu1));
    ctx.lineTo(mx(xu2), my(zu2));
    ctx.lineTo(mx(xl1), my(zl1));
    ctx.lineTo(mx(xl2), my(zl2));
    ctx.stroke();
  }
}

function drawTomographyPlots() {
  const tomo = lastCoinc?.tomography;
  if (!tomo) return;

  // 1. 2D Scattering Angle Heatmap (dtheta_x, dtheta_y)
  const c2d = $("canvasTomo2d");
  if (c2d && tomo.angle_2d_counts?.length) {
    const { ctx, w, h } = prepCanvas(c2d);
    const pad = { left: 48, right: 16, top: 14, bottom: 28 };
    const size = Math.min(w - pad.left - pad.right, h - pad.top - pad.bottom);
    const x0 = pad.left + (w - pad.left - pad.right - size) * 0.5;
    const y0 = pad.top;
    const n = tomo.angle_2d_bins;
    const maxC = Math.max(1, ...tomo.angle_2d_counts);
    const cell = size / n;
    for (let by = 0; by < n; by++) {
      for (let bx = 0; bx < n; bx++) {
        const c = tomo.angle_2d_counts[by * n + bx];
        const t = c / maxC;
        const r = Math.round(15 + 240 * Math.pow(t, 0.65));
        const g = Math.round(23 + 185 * Math.sin(t * Math.PI * 0.85));
        const b = Math.round(42 + 200 * (1 - t) * (t > 0 ? 1 : 0));
        ctx.fillStyle = c === 0 ? "#0b1220" : `rgb(${r},${g},${b})`;
        ctx.fillRect(x0 + bx * cell, y0 + (n - 1 - by) * cell, Math.ceil(cell), Math.ceil(cell));
      }
    }
    ctx.strokeStyle = "#475569";
    ctx.strokeRect(x0, y0, size, size);
    const m = tomo.angle_2d_max_mrad;
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
    ctx.fillText(`-${m.toFixed(0)}`, x0 - 4, y0 + size + 12);
    ctx.fillText("0 mrad", x0 + size * 0.5 - 16, y0 + size + 12);
    ctx.fillText(`+${m.toFixed(0)}`, x0 + size - 18, y0 + size + 12);
    ctx.fillText(`+${m.toFixed(0)}`, 6, y0 + 10);
    ctx.fillText(`-${m.toFixed(0)}`, 6, y0 + size);
  }

  // 2. Highland theta_RMS vs Atomic Number Z
  const cRz = $("canvasTomoRmsZ");
  if (cRz && tomo.rms_vs_z_curve?.length) {
    const { ctx, w, h } = prepCanvas(cRz);
    const pad = { left: 48, right: 20, top: 18, bottom: 30 };
    const pw = Math.max(20, w - pad.left - pad.right);
    const ph = Math.max(20, h - pad.top - pad.bottom);
    const pts = tomo.rms_vs_z_curve;
    const zMax = 90;
    const yMax = Math.max(5, ...pts.map((p) => p.highland_theta0_mrad), tomo.measured_rms_theta_x_mrad) * 1.18;
    const mx = (z) => pad.left + (z / zMax) * pw;
    const my = (v) => pad.top + ph - (v / yMax) * ph;
    ctx.strokeStyle = "rgba(148,163,184,0.16)";
    for (let i = 0; i <= 4; i++) {
      const gy = pad.top + (ph * i) / 4;
      ctx.beginPath(); ctx.moveTo(pad.left, gy); ctx.lineTo(pad.left + pw, gy); ctx.stroke();
      ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
      ctx.fillText(((yMax * (4 - i)) / 4).toFixed(1), 6, gy + 3);
    }
    ctx.strokeStyle = "#475569"; ctx.strokeRect(pad.left, pad.top, pw, ph);
    ctx.strokeStyle = "#38bdf8"; ctx.lineWidth = 1.8;
    ctx.beginPath();
    pts.forEach((p, i) => {
      if (i === 0) ctx.moveTo(mx(p.atomic_z), my(p.highland_theta0_mrad));
      else ctx.lineTo(mx(p.atomic_z), my(p.highland_theta0_mrad));
    });
    ctx.stroke();
    for (const p of pts) {
      const active = p.material === tomo.target_material;
      const px = mx(p.atomic_z), py = my(p.highland_theta0_mrad);
      ctx.fillStyle = active ? "#facc15" : "#38bdf8";
      ctx.beginPath(); ctx.arc(px, py, active ? 5 : 3.2, 0, Math.PI * 2); ctx.fill();
      ctx.fillStyle = active ? "#fde047" : "#cbd5e1";
      ctx.font = "10px monospace";
      ctx.fillText(p.material, px - 8, py - 7);
    }
    // Measured MC RMS star for active target
    const pmx = mx(tomo.target_atomic_z), pmy = my(tomo.measured_rms_theta_x_mrad);
    ctx.strokeStyle = "#f43f5e"; ctx.lineWidth = 2;
    ctx.beginPath(); ctx.moveTo(pmx - 5, pmy - 5); ctx.lineTo(pmx + 5, pmy + 5);
    ctx.moveTo(pmx + 5, pmy - 5); ctx.lineTo(pmx - 5, pmy + 5); ctx.stroke();
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
    ctx.fillText("Atomic Number Z (X = Measured MC RMS)", pad.left + pw * 0.25, h - 6);
  }

  // 3. PoCA Z-Profile (Scattering Power vs Z)
  const cPoca = $("canvasTomoPoca");
  if (cPoca && tomo.poca_z_centers_mm?.length) {
    const { ctx, w, h } = prepCanvas(cPoca);
    const pad = { left: 52, right: 20, top: 16, bottom: 28 };
    const pw = Math.max(20, w - pad.left - pad.right);
    const ph = Math.max(20, h - pad.top - pad.bottom);
    const zs = tomo.poca_z_centers_mm;
    const vals = tomo.poca_z_scattering_power;
    const zMin = zs[0], zMax = Math.max(zMin + 1, zs[zs.length - 1]);
    const yMax = Math.max(1e-3, ...vals) * 1.15;
    const mx = (z) => pad.left + ((z - zMin) / (zMax - zMin)) * pw;
    const my = (v) => pad.top + ph - (v / yMax) * ph;

    // True target slab band
    const tx1 = mx(-tomo.target_thick_mm * 0.5);
    const tx2 = mx(tomo.target_thick_mm * 0.5);
    ctx.fillStyle = "rgba(16, 185, 129, 0.14)";
    ctx.fillRect(tx1, pad.top, Math.max(2, tx2 - tx1), ph);
    ctx.strokeStyle = "#475569"; ctx.strokeRect(pad.left, pad.top, pw, ph);

    const bwPx = Math.max(2, pw / zs.length - 2);
    ctx.fillStyle = "rgba(56, 189, 248, 0.72)";
    for (let i = 0; i < zs.length; i++) {
      const bx = mx(zs[i]) - bwPx * 0.5;
      const by = my(vals[i]);
      ctx.fillRect(bx, by, bwPx, pad.top + ph - by);
    }
    if (tomo.reconstructed_target_z_mm != null) {
      const xr = mx(tomo.reconstructed_target_z_mm);
      ctx.save();
      ctx.strokeStyle = "#facc15"; ctx.setLineDash([4, 3]); ctx.lineWidth = 1.6;
      ctx.beginPath(); ctx.moveTo(xr, pad.top); ctx.lineTo(xr, pad.top + ph); ctx.stroke();
      ctx.restore();
      ctx.fillStyle = "#facc15"; ctx.font = "10px monospace";
      ctx.fillText(`PoCA Z = ${tomo.reconstructed_target_z_mm.toFixed(1)} mm`, Math.min(xr + 5, w - 120), pad.top + 12);
    }
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
    for (let i = 0; i <= 4; i++) {
      const zv = zMin + ((zMax - zMin) * i) / 4;
      ctx.fillText(`${zv.toFixed(0)}`, mx(zv) - 10, pad.top + ph + 13);
    }
    ctx.fillText("PoCA Z [mm]", pad.left + pw * 0.45, h - 3);
  }
  drawVoxelPocaSlices();
}


// === v1.2 Task 1: 3D Voxel PoCA Slice Viewer (XY / XZ / YZ) & CNR ===
function initVoxelSliceControls(vox) {
  const card = $("voxelPocaCard");
  const mEl = $("voxelPocaMetrics");
  if (!card || !mEl) return;
  if (!vox) {
    card.classList.add("hidden");
    return;
  }
  card.classList.remove("hidden");

  const rz = $("rngSliceZ"), ry = $("rngSliceY"), rx = $("rngSliceX");
  if (rz) {
    rz.max = String(vox.nz - 1);
    const zTarget = vox.embedded_material ? vox.embedded_center_mm[2] : 0;
    const iz = Math.max(0, Math.min(vox.nz - 1, Math.floor((zTarget - vox.z_min_mm) / vox.voxel_size_mm[2])));
    rz.value = String(iz);
  }
  if (ry) {
    ry.max = String(vox.ny - 1);
    const yTarget = vox.embedded_material ? vox.embedded_center_mm[1] : 0;
    const iy = Math.max(0, Math.min(vox.ny - 1, Math.floor((yTarget - vox.y_min_mm) / vox.voxel_size_mm[1])));
    ry.value = String(iy);
  }
  if (rx) {
    rx.max = String(vox.nx - 1);
    const xTarget = vox.embedded_material ? vox.embedded_center_mm[0] : 0;
    const ix = Math.max(0, Math.min(vox.nx - 1, Math.floor((xTarget - vox.x_min_mm) / vox.voxel_size_mm[0])));
    rx.value = String(ix);
  }

  const pk = vox.peak_voxel_center_mm
    ? `(${vox.peak_voxel_center_mm[0].toFixed(0)}, ${vox.peak_voxel_center_mm[1].toFixed(0)}, ${vox.peak_voxel_center_mm[2].toFixed(0)}) mm`
    : "—";
  const roiLbl = vox.embedded_material
    ? `${vox.embedded_material} (${vox.embedded_size_mm[0].toFixed(0)}mm)`
    : (currentLang === "tr" ? "Plaka Bölgesi" : "Slab ROI");
  mEl.innerHTML = `
    <div class="metric-card"><span>${currentLang === "tr" ? "Gömülü Hedef / ROI" : "Embedded Target / ROI"}</span><strong>${roiLbl}</strong><small>${vox.nx}×${vox.ny}×${vox.nz} (${vox.voxels_populated} ${currentLang === "tr" ? "dolu" : "hit"})</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "Kontrast-Gürültü (CNR)" : "Contrast-to-Noise (CNR)"}</span><strong>${vox.cnr.toFixed(2)}</strong><small>${currentLang === "tr" ? "Kontrast" : "Contrast"}: ${vox.contrast_ratio.toFixed(2)}×</small></div>
    <div class="metric-card"><span>λ_ROI (${currentLang === "tr" ? "Hedef" : "Target"})</span><strong>${vox.mean_obj_lambda_mrad2_cm.toFixed(1)} mrad²/cm</strong><small>Max: ${vox.max_lambda_mrad2_cm.toFixed(1)}</small></div>
    <div class="metric-card"><span>λ_BG (${currentLang === "tr" ? "Arka Plan" : "Background"})</span><strong>${vox.mean_bg_lambda_mrad2_cm.toFixed(1)} mrad²/cm</strong><small>Δv=${vox.voxel_size_mm[0].toFixed(0)}×${vox.voxel_size_mm[1].toFixed(0)}×${vox.voxel_size_mm[2].toFixed(0)}mm</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "Pik Voksel Merkezi" : "Peak Voxel Center"}</span><strong>${pk}</strong><small>${vox.embedded_material ? `True: (${vox.embedded_center_mm[0].toFixed(0)}, ${vox.embedded_center_mm[1].toFixed(0)}, ${vox.embedded_center_mm[2].toFixed(0)})` : "Uniform slab"}</small></div>`;
}

function drawVoxelSliceCanvas(canvasId, nu, nv, getVal, uMin, uMax, vMin, vMax, uLbl, vLbl, maxLam, gtBox, pkUV) {
  const canvas = $(canvasId);
  if (!canvas) return;
  const { ctx, w, h } = prepCanvas(canvas);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);

  const pad = { left: 36, right: 12, top: 10, bottom: 24 };
  const pw = Math.max(20, w - pad.left - pad.right);
  const ph = Math.max(20, h - pad.top - pad.bottom);
  const cw = pw / nu;
  const ch = ph / nv;
  const norm = Math.max(1e-3, maxLam);

  for (let iv = 0; iv < nv; iv++) {
    for (let iu = 0; iu < nu; iu++) {
      const val = getVal(iu, iv);
      if (val <= 0) continue;
      const t = Math.min(1, Math.sqrt(val / norm));
      const r = Math.round(20 + 235 * Math.pow(t, 0.7));
      const g = Math.round(30 + 195 * Math.sin(t * Math.PI * 0.85));
      const b = Math.round(60 + 185 * (1 - t));
      ctx.fillStyle = `rgb(${r},${g},${b})`;
      ctx.fillRect(pad.left + iu * cw, pad.top + (nv - 1 - iv) * ch, Math.ceil(cw), Math.ceil(ch));
    }
  }
  ctx.strokeStyle = "#475569";
  ctx.strokeRect(pad.left, pad.top, pw, ph);

  const mu = (u) => pad.left + ((u - uMin) / Math.max(1e-6, uMax - uMin)) * pw;
  const mv = (v) => pad.top + ph - ((v - vMin) / Math.max(1e-6, vMax - vMin)) * ph;

  if (gtBox) {
    const [u0, u1, v0, v1] = gtBox;
    const x1 = mu(u0), x2 = mu(u1), y1 = mv(v1), y2 = mv(v0);
    ctx.save();
    ctx.strokeStyle = "#34d399";
    ctx.setLineDash([4, 3]);
    ctx.lineWidth = 1.6;
    ctx.strokeRect(x1, y1, Math.max(2, x2 - x1), Math.max(2, y2 - y1));
    ctx.restore();
  }
  if (pkUV) {
    const px = mu(pkUV[0]), py = mv(pkUV[1]);
    ctx.strokeStyle = "#facc15";
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    ctx.moveTo(px - 5, py); ctx.lineTo(px + 5, py);
    ctx.moveTo(px, py - 5); ctx.lineTo(px, py + 5);
    ctx.stroke();
  }

  ctx.fillStyle = "#94a3b8";
  ctx.font = "9px monospace";
  ctx.fillText(`${uMin.toFixed(0)}`, pad.left - 2, pad.top + ph + 11);
  ctx.fillText(`${uLbl} [mm]`, pad.left + pw * 0.38, pad.top + ph + 19);
  ctx.fillText(`${uMax.toFixed(0)}`, pad.left + pw - 20, pad.top + ph + 11);
  ctx.fillText(`${vMax.toFixed(0)}`, 2, pad.top + 9);
  ctx.fillText(`${vMin.toFixed(0)}`, 2, pad.top + ph);
}

function drawVoxelPocaSlices() {
  const vox = lastCoinc?.tomography?.voxel_poca;
  if (!vox || !vox.lambda_mrad2_cm?.length) return;
  const { nx, ny, nz } = vox;
  const iz = Math.max(0, Math.min(nz - 1, Number($("rngSliceZ")?.value) || 0));
  const iy = Math.max(0, Math.min(ny - 1, Number($("rngSliceY")?.value) || 0));
  const ix = Math.max(0, Math.min(nx - 1, Number($("rngSliceX")?.value) || 0));

  const zPos = vox.z_min_mm + (iz + 0.5) * vox.voxel_size_mm[2];
  const yPos = vox.y_min_mm + (iy + 0.5) * vox.voxel_size_mm[1];
  const xPos = vox.x_min_mm + (ix + 0.5) * vox.voxel_size_mm[0];
  if ($("lblSliceZ")) $("lblSliceZ").textContent = `${zPos.toFixed(0)}mm`;
  if ($("lblSliceY")) $("lblSliceY").textContent = `${yPos.toFixed(0)}mm`;
  if ($("lblSliceX")) $("lblSliceX").textContent = `${xPos.toFixed(0)}mm`;

  const at = (x, y, z) => vox.lambda_mrad2_cm[(z * ny + y) * nx + x] || 0;
  const maxLam = Math.max(vox.max_lambda_mrad2_cm || 1, 1);
  const hasEmb = Boolean(vox.embedded_material);
  const [cx, cy, cz] = vox.embedded_center_mm;
  const [sx, sy, sz] = vox.embedded_size_mm;
  const pk = vox.peak_voxel_center_mm;

  drawVoxelSliceCanvas(
    "canvasPocaXY", nx, ny, (x, y) => at(x, y, iz),
    vox.x_min_mm, vox.x_max_mm, vox.y_min_mm, vox.y_max_mm, "X", "Y", maxLam,
    hasEmb && Math.abs(zPos - cz) <= 0.5 * sz ? [cx - 0.5 * sx, cx + 0.5 * sx, cy - 0.5 * sy, cy + 0.5 * sy] : null,
    pk ? [pk[0], pk[1]] : null
  );
  drawVoxelSliceCanvas(
    "canvasPocaXZ", nx, nz, (x, z) => at(x, iy, z),
    vox.x_min_mm, vox.x_max_mm, vox.z_min_mm, vox.z_max_mm, "X", "Z", maxLam,
    hasEmb && Math.abs(yPos - cy) <= 0.5 * sy ? [cx - 0.5 * sx, cx + 0.5 * sx, cz - 0.5 * sz, cz + 0.5 * sz] : null,
    pk ? [pk[0], pk[2]] : null
  );
  drawVoxelSliceCanvas(
    "canvasPocaYZ", ny, nz, (y, z) => at(ix, y, z),
    vox.y_min_mm, vox.y_max_mm, vox.z_min_mm, vox.z_max_mm, "Y", "Z", maxLam,
    hasEmb && Math.abs(xPos - cx) <= 0.5 * sx ? [cy - 0.5 * sy, cy + 0.5 * sy, cz - 0.5 * sz, cz + 0.5 * sz] : null,
    pk ? [pk[1], pk[2]] : null
  );
}


// === v1.2 Task 2: Live STM32 / Web Serial DAQ Bridge & Poisson Simulator ===
let liveDaqLines = [];
let liveDaqReport = null;
let liveSimTimer = null;
let liveSimTick = 0;
let liveSerialPort = null;
let liveSerialReader = null;
let liveSerialRunning = false;

function stopLiveSim() {
  if (liveSimTimer) {
    clearInterval(liveSimTimer);
    liveSimTimer = null;
  }
  const btn = $("btnLiveSim");
  if (btn) btn.textContent = t("btnLiveSim");
}

function clearLiveDaq() {
  stopLiveSim();
  liveDaqLines = [];
  liveDaqReport = null;
  liveSimTick = 0;
  if ($("hwLiveMetrics")) $("hwLiveMetrics").innerHTML = "";
  const c = $("canvasHwLive");
  if (c) {
    const { ctx, w, h } = prepCanvas(c);
    ctx.fillStyle = "#0b1220";
    ctx.fillRect(0, 0, w, h);
  }
}

async function flushLiveDaqIngest() {
  if (!liveDaqLines.length) return;
  try {
    const res = await fetch("/api/hardware-live", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        stream_text: liveDaqLines.slice(-120).join("\n"),
        coincidence_window_ns: Number($("inpHwWin")?.value) || 15,
        label: liveSerialRunning ? "STM32 Web Serial" : (currentLang === "tr" ? "STM32 Canlı Simülasyon" : "STM32 Live Sim"),
      }),
    });
    const d = await res.json();
    if (!res.ok) return;
    liveDaqReport = d;
    renderHwLiveMetrics();
    drawHwLivePlot();
  } catch {
    // ignore transient stream poll errors
  }
}

function toggleLiveSimDaq() {
  if (liveSimTimer) {
    stopLiveSim();
    return;
  }
  const btn = $("btnLiveSim");
  if (btn) btn.textContent = currentLang === "tr" ? "⏹ Simülatörü Durdur" : "⏹ Stop Simulator";
  liveSimTimer = setInterval(() => {
    const tSec = liveSimTick * 0.25;
    const hv = 750 + Math.min(280, liveSimTick * 8);
    // Realistic PMT HV plateau sigmoid + cosmic muon coincidence baseline
    const plateau = 480 / (1 + Math.exp(-(hv - 840) / 18)) + 0.12 * Math.max(0, hv - 960);
    const r1 = Math.max(5, plateau + (Math.random() - 0.5) * 28);
    const r2 = Math.max(5, plateau * 0.96 + (Math.random() - 0.5) * 26);
    const rc = Math.max(0.2, 4.5 / (1 + Math.exp(-(hv - 835) / 16)) + (Math.random() - 0.5) * 0.8);
    liveDaqLines.push(JSON.stringify({ t_s: Number(tSec.toFixed(2)), ch1_hz: Number(r1.toFixed(1)), ch2_hz: Number(r2.toFixed(1)), coinc_hz: Number(rc.toFixed(2)), hv_v: hv }));
    liveSimTick += 1;
    flushLiveDaqIngest();
  }, 300);
}

async function toggleLiveSerialDaq() {
  if (liveSerialRunning) {
    liveSerialRunning = false;
    try { await liveSerialReader?.cancel(); } catch {}
    try { await liveSerialPort?.close(); } catch {}
    liveSerialReader = null;
    liveSerialPort = null;
    if ($("btnLiveSerial")) $("btnLiveSerial").textContent = t("btnLiveSerial");
    return;
  }
  if (!("serial" in navigator)) {
    setAdvisory(
      currentLang === "tr"
        ? "Web Serial API bu tarayıcıda desteklenmiyor (Chrome/Edge kullanın veya Canlı STM32 Simülatörünü başlatın)."
        : "Web Serial API is not supported in this browser (use Chrome/Edge or start the Live STM32 Simulator).",
      "warn-text"
    );
    return;
  }
  try {
    stopLiveSim();
    const baudRate = Number($("selLiveBaud")?.value) || 115200;
    liveSerialPort = await navigator.serial.requestPort();
    await liveSerialPort.open({ baudRate });
    liveSerialRunning = true;
    if ($("btnLiveSerial")) $("btnLiveSerial").textContent = currentLang === "tr" ? "⏹ Seri Portu Kapat" : "⏹ Disconnect";
    const decoder = new TextDecoderStream();
    liveSerialPort.readable.pipeTo(decoder.writable).catch(() => {});
    liveSerialReader = decoder.readable.getReader();
    let buf = "";
    while (liveSerialRunning) {
      const { value, done } = await liveSerialReader.read();
      if (done) break;
      buf += value;
      const parts = buf.split(/\r?\n/);
      buf = parts.pop() || "";
      let added = false;
      for (const ln of parts) {
        if (ln.trim()) {
          liveDaqLines.push(ln.trim());
          added = true;
        }
      }
      if (added) await flushLiveDaqIngest();
    }
  } catch (e) {
    liveSerialRunning = false;
    if ($("btnLiveSerial")) $("btnLiveSerial").textContent = t("btnLiveSerial");
    setAdvisory(`Serial DAQ: ${e.message}`, "warn-text");
  }
}

function transferLiveDaqToHv() {
  if (!liveDaqReport?.hv_plateau_csv) {
    setAdvisory(
      currentLang === "tr"
        ? "HV plato aktarımı için akışta en az 4 HV_V paketi olmalı (Canlı Simülatörü ~2 sn çalıştırın)."
        : "Need at least 4 packets with HV_V in the live stream (run Live Simulator for ~2 s).",
      "warn-text"
    );
    return;
  }
  if ($("txtLabScanCsv")) $("txtLabScanCsv").value = liveDaqReport.hv_plateau_csv;
  if ($("selLabScanMode")) $("selLabScanMode").value = "hv-plateau";
  activateTab("calib");
  $("btnRunLabScan")?.click();
  setAdvisory(currentLang === "tr" ? "✓ Canlı STM32 HV akışı EC HV Plato analizine aktarıldı." : "✓ Live STM32 HV stream transferred to EC HV Plateau.");
}

function renderHwLiveMetrics() {
  const el = $("hwLiveMetrics");
  if (!el || !liveDaqReport) return;
  const d = liveDaqReport;
  el.innerHTML = `
    <div class="metric-card"><span>Ch1 (${currentLang === "tr" ? "Ort." : "Mean"})</span><strong>${d.mean_ch1_hz.toFixed(1)} Hz</strong><small>${d.packets_parsed} ${currentLang === "tr" ? "paket" : "pkts"}</small></div>
    <div class="metric-card"><span>Ch2 (${currentLang === "tr" ? "Ort." : "Mean"})</span><strong>${d.mean_ch2_hz.toFixed(1)} Hz</strong><small>T = ${d.live_time_s.toFixed(1)} s</small></div>
    <div class="metric-card"><span>${currentLang === "tr" ? "Çakışma (Toplam)" : "Coinc (Total)"}</span><strong>${d.mean_coinc_hz.toFixed(2)} Hz</strong><small>Net: ${d.net_true_coinc_hz.toFixed(2)} Hz</small></div>
    <div class="metric-card"><span>R_acc (2τR₁R₂)</span><strong>${d.estimated_accidental_hz.toExponential(2)} Hz</strong><small>${d.label}</small></div>
    <div class="metric-card"><span>${t("hwHvPlateauCsv")}</span><strong>${d.hv_plateau_csv ? "✓ Ready" : "—"}</strong><small>${d.hv_plateau_csv ? (currentLang === "tr" ? "EC'ye aktarıma hazır" : "Ready for EC") : "No HV column"}</small></div>`;
}

function drawHwLivePlot() {
  const c = $("canvasHwLive");
  if (!c || !liveDaqReport || !liveDaqReport.t_s?.length) return;
  const { ctx, w, h } = prepCanvas(c);
  ctx.fillStyle = "#0b1220";
  ctx.fillRect(0, 0, w, h);

  const d = liveDaqReport;
  const pad = { left: 48, right: 16, top: 12, bottom: 24 };
  const pw = Math.max(20, w - pad.left - pad.right);
  const ph = Math.max(20, h - pad.top - pad.bottom);
  const tMin = d.t_s[0];
  const tMax = Math.max(tMin + 0.5, d.t_s[d.t_s.length - 1]);
  const yMax = Math.max(10, ...d.ch1_hz, ...d.ch2_hz, ...d.coinc_hz) * 1.15;

  const mx = (t) => pad.left + ((t - tMin) / (tMax - tMin)) * pw;
  const my = (v) => pad.top + ph - (v / yMax) * ph;

  ctx.strokeStyle = "rgba(148,163,184,0.16)";
  for (let i = 0; i <= 4; i++) {
    const gy = pad.top + (ph * i) / 4;
    ctx.beginPath(); ctx.moveTo(pad.left, gy); ctx.lineTo(pad.left + pw, gy); ctx.stroke();
    ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
    ctx.fillText(((yMax * (4 - i)) / 4).toFixed(0), 6, gy + 3);
  }
  ctx.strokeStyle = "#475569"; ctx.strokeRect(pad.left, pad.top, pw, ph);

  const drawSeries = (arr, color, lw) => {
    ctx.strokeStyle = color; ctx.lineWidth = lw;
    ctx.beginPath();
    arr.forEach((v, i) => {
      const x = mx(d.t_s[i]), y = my(v);
      if (i === 0) ctx.moveTo(x, y); else ctx.lineTo(x, y);
    });
    ctx.stroke();
  };
  drawSeries(d.ch1_hz, "#38bdf8", 1.8);
  drawSeries(d.ch2_hz, "#f59e0b", 1.5);
  drawSeries(d.coinc_hz, "#34d399", 2.0);

  ctx.fillStyle = "#94a3b8"; ctx.font = "10px monospace";
  ctx.fillText(`${tMin.toFixed(1)}s`, pad.left, pad.top + ph + 14);
  ctx.fillText("Time [s]", pad.left + pw * 0.45, pad.top + ph + 14);
  ctx.fillText(`${tMax.toFixed(1)}s`, pad.left + pw - 28, pad.top + ph + 14);
}

function loadAboutVersion() {
  const esc = (x) => String(x).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  fetch("/api/version").then((r) => r.json()).then((d) => {
    if ($("aboutBuild")) $("aboutBuild").textContent = `v${d.version} · ${d.build}`;
    const box = $("aboutChangelog");
    if (!box) return;
    if (!d.changelog_available) { box.textContent = t("aboutChangelogMissing"); return; }
    box.innerHTML = d.changelog.map((e) => `<details><summary><b>${esc(e.version)}</b> ${esc(e.date)}</summary><pre class="code-pre" style="white-space:pre-wrap;max-height:180px;overflow:auto;">${esc(e.body || t("aboutChangelogEmpty"))}</pre></details>`).join("");
  }).catch(() => { if ($("aboutChangelog")) $("aboutChangelog").textContent = t("aboutVersionLoadFailed"); });
}

let lastAssistantGuide = null;

async function runAssistantAsk() {
  const query = $("asstQuery")?.value?.trim() || "";
  const model = $("asstModel")?.value?.trim() || "qwen2.5:7b";
  const ollama_url = $("asstOllamaUrl")?.value?.trim() || "http://127.0.0.1:11434";
  if ($("asstStatus")) $("asstStatus").textContent = t("asstAsking");
  try {
    const r = await fetch("/api/assistant-ask", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ query, lang: currentLang, model, ollama_url, timeout_ms: 2500 }),
    });
    const d = await r.json();
    if (!r.ok) throw new Error(d.error || d.message || "Assistant error");
    if ($("asstAnswer")) $("asstAnswer").textContent = d.answer || "";
    if ($("asstStatus")) {
      $("asstStatus").textContent = d.not_in_docs
        ? t("asstStatusNotInDocs")
        : d.used_llm
          ? t("asstStatusLlm")
          : t("asstStatusFallback");
    }
    const srcBox = $("asstSources");
    if (srcBox) {
      const esc = (x) => String(x).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
      const hits = d.sources || [];
      srcBox.innerHTML = hits.length
        ? hits.map((h) => `<div class="asst-src-item"><div><strong>${esc(h.source_file)}</strong> · <code>${esc(h.section)}</code> <span class="muted">(${Number(h.score).toFixed(2)})</span></div><div class="muted">${esc(h.snippet)}</div></div>`).join("")
        : `<div class="muted">${t("asstNoSources")}</div>`;
    }
  } catch (err) {
    if ($("asstStatus")) $("asstStatus").textContent = `${t("errWord")}: ${err.message}`;
  }
}

async function runAssistantGuide() {
  if ($("asstGuideOut")) $("asstGuideOut").textContent = t("asstGuiding");
  if ($("btnAsstApply")) $("btnAsstApply").disabled = true;
  lastAssistantGuide = null;
  try {
    const r = await fetch("/api/assistant-guide", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        measurement: $("asstMeas")?.value || "gamma_spec",
        crystal: $("asstCrystal")?.value || "lyso",
        sensor: $("asstSensor")?.value || "sipm",
        electronics: $("asstElec")?.value || "tia",
        lang: currentLang,
      }),
    });
    const d = await r.json();
    if (!r.ok) throw new Error(d.error || d.message || "Guide error");
    lastAssistantGuide = d;
    if ($("asstGuideOut")) {
      const lines = [d.summary];
      if (d.blocked_reason) lines.push(d.blocked_reason);
      $("asstGuideOut").textContent = lines.join("\n\n");
    }
    if ($("btnAsstApply")) $("btnAsstApply").disabled = !d.can_apply;
  } catch (err) {
    if ($("asstGuideOut")) $("asstGuideOut").textContent = `${t("errWord")}: ${err.message}`;
  }
}

async function applyAssistantRecommendation() {
  const payload = lastAssistantGuide?.apply_payload;
  if (!payload || !$("selGallery")) return;
  $("selGallery").value = payload.gallery_id;
  await runGalleryEntry();
  if (payload.target_tab) activateTab(payload.target_tab);
  setAdvisory(tf("asstApplied", { id: payload.gallery_id, tab: payload.target_tab || "3d" }));
}

// === Compare My Measurement (MW.3, experimental) inside Calibration tab ===
const UCMP_PRESETS = {
  lyso_sipm: { crystal: "LYSO 3x3x20 mm", sensor: "SiPM 6 mm", bias_v: 29.5, temperature_c: 21.0, electronics: "Fast TIA" },
  nai_pmt: { crystal: "NaI(Tl) 2x2 in", sensor: "PMT", bias_v: 950.0, temperature_c: 22.0, electronics: "CSA + CR-RC" },
  labr3_sipm: { crystal: "LaBr3:Ce 10x10x10 mm", sensor: "SiPM 6 mm", bias_v: 55.0, temperature_c: 20.0, electronics: "Fast TIA" },
};

function populateUserCompareDatalists() {
  const cat = appState?.catalog || [];
  const dlC = $("dlUcmpCrystal");
  if (dlC) {
    const scints = cat.filter((c) => c.category === "scintillator");
    dlC.innerHTML =
      scints.map((c) => `<option value="${escapeHtml(c.part_number || c.id)}"></option>`).join("") +
      `<option value="none"></option>`;
  }
  const dlS = $("dlUcmpSensor");
  if (dlS) {
    const sens = cat.filter((c) => c.category === "sipm" || c.category === "pmt");
    dlS.innerHTML = sens
      .map((c) => `<option value="${escapeHtml(`${c.vendor} ${c.part_number}`.trim())}"></option>`)
      .join("");
  }
}

// Strict finite number parser: rejects null, undefined, booleans, empty/whitespace strings, NaN, Infinity.
// (In JS, Number(null) === 0 and Number("") === 0, which would fabricate 0 for missing measurements.)
function strictFiniteNumber(v) {
  if (v == null || typeof v === "boolean") return null;
  if (typeof v === "string") {
    if (v.trim() === "") return null;
  } else if (typeof v !== "number") {
    return null;
  }
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

// Strict project-parameter reader: no invented fallback values (DZ.2).
// Returns { value, unit, fromParam } or null when the expression is missing/non-numeric.
function strictProjectNumber(expr, params) {
  const s = String(expr ?? "").trim();
  if (!s) return null;
  const hasParam = Boolean(params && Object.prototype.hasOwnProperty.call(params, s));
  const def = hasParam ? params[s] : null;
  const raw = def ? String(def.expr ?? "").trim() : s;
  if (!raw) return null;
  const v = strictFiniteNumber(raw);
  if (v == null) return null;
  return { value: v, unit: def ? String(def.unit ?? "").trim() : "", fromParam: hasParam };
}

// Bias voltage of the project in Volts, with the parameter unit checked and converted.
// Direct numeric literals in sensor.bias_v are defined in Volts by schema; parameter references
// convert V / kV / mV / uV (µV) to V and reject missing or unknown units without guessing.
function ucmpProjectBiasV(proj) {
  const r = strictProjectNumber(proj?.sensor?.bias_v, proj?.parameters);
  if (!r) return { biasV: null, warn: null };
  let volts = null;
  if (!r.fromParam) {
    volts = r.value;
  } else {
    const rawUnit = r.unit.replace(/\s+/g, "");
    const u = rawUnit.toLowerCase();
    if (rawUnit === "MV") {
      return { biasV: null, warn: "unit", unit: r.unit };
    } else if (u === "v" || u === "volt" || u === "volts" || u === "vdc") {
      volts = r.value;
    } else if (u === "kv" || u === "kilovolt" || u === "kilovolts") {
      volts = r.value * 1e3;
    } else if (u === "mv" || u === "millivolt" || u === "millivolts") {
      volts = r.value * 1e-3;
    } else if (u === "uv" || u === "µv" || u === "μv" || u === "microvolt" || u === "microvolts") {
      volts = r.value * 1e-6;
    } else {
      return { biasV: null, warn: "unit", unit: r.unit };
    }
  }
  if (!Number.isFinite(volts) || volts <= 0) return { biasV: null, warn: null };
  return { biasV: Number(volts.toPrecision(10)), warn: null };
}

// Temperature of the project in °C, with the unit taken from the project itself.
// Kelvin vs °C that cannot be told apart => null + warning code; outside 200-400 K => rejected.
function ucmpProjectTempC(proj) {
  const senT = String(proj?.sensor?.temperature_k ?? "").trim();
  const elecT = String(proj?.electronics?.temperature_k ?? "").trim();
  const name = senT || (elecT && proj?.parameters?.[elecT] ? elecT : "T_op");
  const r = strictProjectNumber(name, proj?.parameters);
  if (!r) return { tempC: null, warn: "missing" };
  const u = r.unit.toLowerCase().replace(/\s+/g, "").replace("℃", "c").replace("°", "").replace("deg", "");
  let k = null;
  if (u === "k" || u === "kelvin") k = r.value;
  else if (u === "c" || u === "celsius") k = r.value + 273.15;
  else return { tempC: null, warn: "unit" };
  if (!(k >= 200 && k <= 400)) return { tempC: null, warn: "range", k };
  return { tempC: Number((k - 273.15).toFixed(2)), warn: null };
}

function ucmpComputeActiveSetup(proj, catalog) {
  const cat = catalog || [];
  const scintId = String(proj?.scintillator_component_id ?? "").trim();
  const senId = String(proj?.sensor?.component_id ?? "").trim();
  const elecId = String(proj?.electronics?.circuit_component_id ?? "").trim();
  const scintObj = scintId ? cat.find((c) => c.id === scintId) : null;
  const senObj = senId ? cat.find((c) => c.id === senId) : null;
  const elecObj = elecId ? cat.find((c) => c.id === elecId) : null;
  const bias = ucmpProjectBiasV(proj);
  const temp = ucmpProjectTempC(proj);
  const out = {
    crystal: String(scintObj ? scintObj.part_number : scintId).trim(),
    sensor: (senObj ? `${senObj.vendor} ${senObj.part_number}` : senId).trim(),
    bias: bias.biasV == null ? "" : String(bias.biasV),
    temp: temp.tempC == null ? "" : String(temp.tempC),
    elec: String(elecObj ? elecObj.part_number : elecId).trim(),
    biasWarn: bias.warn,
    tempWarn: temp.warn,
    tempK: temp.k,
  };
  out.missing = [];
  if (!out.crystal) out.missing.push("crystal");
  if (!out.sensor) out.missing.push("sensor");
  if (!out.bias) out.missing.push("bias");
  if (!out.temp) out.missing.push("temperature");
  return out;
}

function applyUserCompareSetupPreset(key) {
  if (key === "custom") return;
  const warnEl = $("ucmpSetupWarn");
  if (warnEl) { warnEl.classList.add("hidden"); warnEl.textContent = ""; }
  if (key === "active") {
    const o = ucmpComputeActiveSetup(project || {}, appState?.catalog);
    if ($("inpUcmpCrystal")) $("inpUcmpCrystal").value = o.crystal;
    if ($("inpUcmpSensor")) $("inpUcmpSensor").value = o.sensor;
    if ($("inpUcmpBias")) $("inpUcmpBias").value = o.bias;
    if ($("inpUcmpTemp")) $("inpUcmpTemp").value = o.temp;
    if ($("inpUcmpElec")) $("inpUcmpElec").value = o.elec;
    const msgs = [];
    if (o.biasWarn === "unit") msgs.push(t("ucmpBiasWarnUnit"));
    if (o.tempWarn === "unit") msgs.push(t("ucmpTempWarnUnit"));
    else if (o.tempWarn === "range") msgs.push(tf("ucmpTempWarnRange", { k: ucmpFx(o.tempK, 1) }));
    else if (o.tempWarn === "missing") msgs.push(t("ucmpTempWarnMissing"));
    if (o.missing.length) msgs.push(tf("ucmpSetupWarnMissing", { fields: o.missing.join(", ") }));
    if (warnEl && msgs.length) {
      warnEl.textContent = msgs.join(" ");
      warnEl.classList.remove("hidden");
    }
    return;
  }
  const p = UCMP_PRESETS[key];
  if (!p) return;
  if ($("inpUcmpCrystal")) $("inpUcmpCrystal").value = p.crystal;
  if ($("inpUcmpSensor")) $("inpUcmpSensor").value = p.sensor;
  if ($("inpUcmpBias")) $("inpUcmpBias").value = String(p.bias_v);
  if ($("inpUcmpTemp")) $("inpUcmpTemp").value = String(p.temperature_c);
  if ($("inpUcmpElec")) $("inpUcmpElec").value = p.electronics;
}

async function loadUserCompareRuns(preferId) {
  const sel = $("selUcmpRun");
  if (!sel) return;
  const prev = preferId || sel.value || lastRun?.run_id || "";
  try {
    const res = await fetch("/api/runs");
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const data = await readJson(res);
    const runs = (data.runs || [])
      .filter((r) => !r.problem && r.kind === "study")
      .sort((a, b) => b.created_unix - a.created_unix);
    if (!runs.length) {
      sel.innerHTML = `<option value="">${escapeHtml(t("ucmpNoRuns"))}</option>`;
      return;
    }
    sel.innerHTML = runs
      .map((r) => {
        const lbl = `${r.run_id} · ${r.project_name || r.label || "study"}`;
        return `<option value="${escapeHtml(r.run_id)}">${escapeHtml(lbl.length > 62 ? lbl.slice(0, 59) + "…" : lbl)}</option>`;
      })
      .join("");
    if (prev && runs.some((r) => r.run_id === prev)) {
      sel.value = prev;
    } else {
      sel.value = runs[0].run_id;
    }
  } catch (_) {
    sel.innerHTML = `<option value="">${escapeHtml(t("ucmpNoRuns"))}</option>`;
  }
}

async function handleUserCompareFileSelect(file) {
  if (!file) return;
  const isChn = /\.chn$/i.test(file.name);
  if (isChn) {
    const b64 = arrayBufferToBase64(await file.arrayBuffer());
    ucmpSelectedFile = { name: file.name, isBinary: true, text: "", base64: b64, size: file.size };
  } else {
    const text = await file.text();
    ucmpSelectedFile = { name: file.name, isBinary: false, text, base64: null, size: file.size };
  }
  const chip = $("ucmpFileInfo");
  if (chip) {
    chip.textContent = `${file.name} (${(file.size / 1024).toFixed(1)} KB)`;
    chip.classList.remove("muted");
  }
  if ($("ucmpGateBanner")) $("ucmpGateBanner").classList.add("hidden");
}

function ucmpFormatXAxisLabel(rawUnit) {
  const u = String(rawUnit || "channel").trim() || "channel";
  const low = u.toLowerCase();
  if (low === "kev") return currentLang === "tr" ? "Enerji [keV]" : "Energy [keV]";
  if (low === "mev") return currentLang === "tr" ? "Enerji [MeV]" : "Energy [MeV]";
  if (low === "mv") return currentLang === "tr" ? "Darbe Yüksekliği [mV]" : "Pulse Height [mV]";
  if (low === "ns") return currentLang === "tr" ? "Zaman [ns]" : "Time [ns]";
  if (low === "channel" || low === "ch") return currentLang === "tr" ? "Kanal [ch]" : "Channel [ch]";
  return `${currentLang === "tr" ? "Eksen" : "Axis"} [${u}]`;
}

function ucmpFmtSigned(v, digits = 2) {
  const n = strictFiniteNumber(v);
  if (n == null) return "—";
  return `${n >= 0 ? "+" : ""}${n.toFixed(digits)}`;
}

function renderUserCompareResults() {
  const d = lastUserCompare;
  const synEl = $("ucmpSyntheticBanner");
  const gateEl = $("ucmpGateBanner");
  const splitEl = $("ucmpSplitBanner");
  const metEl = $("ucmpMetrics");
  if (!d) return;

  const canExport = Boolean(d.comparison_report);
  if ($("btnUcmpExportJson")) $("btnUcmpExportJson").disabled = !canExport;
  if ($("btnUcmpExportHtml")) $("btnUcmpExportHtml").disabled = !canExport;

  if (synEl) {
    if (d.synthetic) {
      synEl.classList.remove("hidden");
      const srvLbl = d.label ? ` · ${d.label}` : "";
      synEl.textContent = `${t("ucmpSynthBanner")}${srvLbl}`;
    } else {
      synEl.classList.add("hidden");
      synEl.textContent = "";
    }
  }

  if (gateEl) {
    if (d.gate && !d.gate.open) {
      gateEl.classList.remove("hidden");
      const reasons = (d.gate.reasons || []).map((r) => `• ${escapeHtml(r)}`).join("<br>");
      gateEl.innerHTML = `<strong>${escapeHtml(t("ucmpGateClosed"))}</strong><br>${reasons}`;
    } else {
      gateEl.classList.add("hidden");
      gateEl.innerHTML = "";
    }
  }

  if (splitEl) {
    splitEl.classList.remove("hidden", "ucmp-banner-ok", "ucmp-banner-warn", "ucmp-banner-info");
    const shaShort = d.dataset_sha256 ? d.dataset_sha256.slice(0, 12) : "—";
    const warnHtml = Array.isArray(d.warnings) && d.warnings.length
      ? `<div style="margin-top:3px;">${d.warnings.map((w) => escapeHtml(w)).join("<br>")}</div>`
      : "";
    if (d.leakage_detected) {
      splitEl.classList.add("ucmp-banner-warn");
      splitEl.innerHTML = `<strong>${escapeHtml(t("ucmpSplitLeak"))}</strong> (SHA-256: <code>${escapeHtml(shaShort)}</code>)${warnHtml}`;
    } else if (d.independent_validation && d.validation_label) {
      splitEl.classList.add("ucmp-banner-ok");
      splitEl.innerHTML = `<strong>${escapeHtml(t("ucmpSplitIndep"))}</strong> · SHA-256: <code>${escapeHtml(shaShort)}</code>`;
    } else if (d.dataset_role === "calibration" || d.dataset_role_label === "ayar") {
      splitEl.classList.add("ucmp-banner-info");
      splitEl.innerHTML = `${escapeHtml(t("ucmpSplitCalib"))} · SHA-256: <code>${escapeHtml(shaShort)}</code>${warnHtml}`;
    } else {
      splitEl.classList.add("ucmp-banner-info");
      splitEl.innerHTML = `${escapeHtml(t("ucmpSplitValNote"))} · SHA-256: <code>${escapeHtml(shaShort)}</code>${warnHtml}`;
    }
  }

  if (!metEl) return;
  const c = d.comparison;
  if (!c) {
    metEl.innerHTML = "";
    return;
  }
  const u = escapeHtml(c.x_unit || "ch");
  const chi2Ndf = ucmpFx(c.chi2_ndf, 3);
  const chi2Val = ucmpFx(c.chi2, 1);
  const ksD = ucmpFx(c.ks_d, 3);
  const ksPNum = strictFiniteNumber(c.ks_p);
  const ksP = ksPNum != null ? ksPNum.toExponential(2) : "—";

  const mp = c.measured_peak;
  const sp = c.simulated_peak;
  const dPosNum = strictFiniteNumber(c.d_position);
  const dPosPctNum = strictFiniteNumber(c.d_position_pct);
  const dPosStr = dPosNum != null
    ? `${ucmpFmtSigned(dPosNum, 2)} ${u}${dPosPctNum != null ? ` (${ucmpFmtSigned(dPosPctNum, 2)}%)` : ""}`
    : "—";
  const peakSub = mp && sp
    ? `${currentLang === "tr" ? "Ölç" : "Meas"}: ${ucmpFx(mp.position, 1)} · Sim: ${ucmpFx(sp.position, 1)} ${u} · scale ${ucmpFx(c.scale, 3)}`
    : `${currentLang === "tr" ? "Tepe uyumu yok" : "Peak unavailable"}`;

  const dFwhmNum = strictFiniteNumber(c.d_fwhm);
  const dResPpNum = strictFiniteNumber(c.d_resolution_pp);
  const dFwhmStr = dFwhmNum != null
    ? `${ucmpFmtSigned(dFwhmNum, 2)} ${u}${dResPpNum != null ? ` (${ucmpFmtSigned(dResPpNum, 2)} pp)` : ""}`
    : "—";
  const fwhmSub = mp && sp
    ? `${currentLang === "tr" ? "Ölç" : "Meas"}: ${ucmpFx(mp.fwhm, 1)} (${ucmpFx(mp.resolution_pct, 2)}%) · Sim: ${ucmpFx(sp.fwhm, 1)} (${ucmpFx(sp.resolution_pct, 2)}%) ${u}`
    : "—";

  const roleBadge = d.leakage_detected
    ? (currentLang === "tr" ? "SIZINTI ⚠" : "LEAKAGE ⚠")
    : d.synthetic
      ? (currentLang === "tr" ? "SENTETİK (Ölçüm değil)" : "SYNTHETIC (Not a meas.)")
      : d.independent_validation && d.validation_label
        ? d.validation_label
        : (d.dataset_role_label || "—");

  metEl.innerHTML = `
    <div class="metric-card">
      <span>${escapeHtml(t("ucmpMetricChi2"))}</span>
      <strong>${chi2Ndf}</strong>
      <small>χ²=${chi2Val} · ndf=${c.ndf ?? "—"} · KS D=${ksD} (p=${ksP})</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("ucmpMetricPeak"))}</span>
      <strong>${dPosStr}</strong>
      <small>${peakSub}</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("ucmpMetricFwhm"))}</span>
      <strong>${dFwhmStr}</strong>
      <small>${fwhmSub}</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("ucmpMetricAudit"))}</span>
      <strong>${escapeHtml(roleBadge)}</strong>
      <small>norm=${ucmpFx(c.norm, 3)}× (${escapeHtml(String(c.normalization || ""))}) · ${c.used_bins ?? "—"} bins · k=${c.n_free_params ?? "—"}</small>
    </div>`;
}

function drawUserCompareEmpty(canvas, hint, xUnitLabel, yUnitLabel) {
  if (!canvas) return;
  const { ctx, w, h } = prepCanvas(canvas);
  const pad = { left: 58, right: 18, top: 24, bottom: 34 };
  const plotW = Math.max(20, w - pad.left - pad.right);
  const plotH = Math.max(20, h - pad.top - pad.bottom);
  ctx.fillStyle = "#0b111b";
  ctx.fillRect(0, 0, w, h);
  // No grid/ticks here: an axis with invented 0-1000 / 0-100 ranges would look like data.
  canvas.dataset.empty = "1";
  canvas.dataset.xUnit = xUnitLabel;
  canvas.dataset.yUnit = yUnitLabel;
  ctx.fillStyle = "#94a3b8";
  ctx.font = "12px monospace";
  ctx.textAlign = "center";
  ctx.fillText(hint, pad.left + plotW * 0.5, pad.top + plotH * 0.5);
  ctx.textAlign = "left";
  drawWatermark(ctx, w, h);
}

// Nearest sample index for an x value on a (possibly non-uniformly spaced) ascending axis.
function ucmpNearestIndex(xs, xv) {
  const n = xs.length;
  if (!n) return -1;
  let lo = 0, hi = n - 1;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (xs[mid] <= xv) lo = mid; else hi = mid;
  }
  return Math.abs(xs[lo] - xv) <= Math.abs(xs[hi] - xv) ? lo : hi;
}

// [left, right] bin edges of sample i = midpoints to the neighbours (half-gap at the ends).
function ucmpBinEdges(xs, i) {
  const n = xs.length;
  const prev = i > 0 ? xs[i - 1] : null;
  const next = i < n - 1 ? xs[i + 1] : null;
  const gapL = prev != null ? xs[i] - prev : (next != null ? next - xs[i] : 0);
  const gapR = next != null ? next - xs[i] : gapL;
  return [xs[i] - gapL / 2, xs[i] + gapR / 2];
}

function ucmpFx(v, d = 2) {
  const n = strictFiniteNumber(v);
  return n == null ? "—" : n.toFixed(d);
}

function drawUserComparePlots() {
  const cOv = $("canvasUcmpOverlay");
  const cRes = $("canvasUcmpResid");
  if (!cOv || !cRes) return;

  const cmp = lastUserCompare?.comparison;
  if (!cmp || !Array.isArray(cmp.x) || cmp.x.length < 2) {
    ucmpPlotGeom = null;
    const defX = ucmpFormatXAxisLabel("keV");
    cOv.dataset.empty = "1"; cRes.dataset.empty = "1";
    drawUserCompareEmpty(cOv, t("ucmpEmptyOverlay"), defX, ucmpLogScale ? t("ucmpAxisLogCounts") : t("ucmpAxisCounts"));
    drawUserCompareEmpty(cRes, t("ucmpEmptyResid"), defX, t("ucmpAxisPull"));
    return;
  }

  cOv.dataset.empty = "0"; cRes.dataset.empty = "0";
  const xs = cmp.x;
  const meas = cmp.measured || [];
  const sim = cmp.simulated || [];
  const pulls = cmp.pull || [];
  const n = xs.length;
  const xMin = xs[0];
  const xMax = Math.max(xMin + 1e-9, xs[n - 1]);
  const xSpan = xMax - xMin;
  const xLabel = ucmpFormatXAxisLabel(cmp.x_unit);
  const yOvLabel = ucmpLogScale ? t("ucmpAxisLogCounts") : t("ucmpAxisCounts");
  const yResLabel = t("ucmpAxisPull");

  // 1. Overlay Spectrum (Measured vs Scaled Simulation)
  {
    const { ctx, w, h } = prepCanvas(cOv);
    const pad = { left: 58, right: 18, top: 24, bottom: 34 };
    const plotW = Math.max(20, w - pad.left - pad.right);
    const plotH = Math.max(20, h - pad.top - pad.bottom);
    ctx.fillStyle = "#0b111b";
    ctx.fillRect(0, 0, w, h);

    const yTrans = (v) => (ucmpLogScale ? Math.log10(Math.max(0, v) + 1) : Math.max(0, v));
    let yMax = 1;
    for (let i = 0; i < n; i++) {
      yMax = Math.max(yMax, yTrans(meas[i] || 0), yTrans(sim[i] || 0));
    }
    const ySc = niceScale(0, yMax * 1.12, 5);
    const yTop = Math.max(1, ySc.niceMax);
    const mx = (xv) => pad.left + ((xv - xMin) / xSpan) * plotW;
    const my = (v) => pad.top + plotH - (Math.min(yTop, Math.max(0, yTrans(v))) / yTop) * plotH;

    // Highlight comparison window
    if (Array.isArray(cmp.window) && cmp.window.length === 2) {
      const wx0 = Math.max(pad.left, mx(cmp.window[0]));
      const wx1 = Math.min(pad.left + plotW, mx(cmp.window[1]));
      if (wx1 > wx0) {
        ctx.fillStyle = "rgba(56, 189, 248, 0.06)";
        ctx.fillRect(wx0, pad.top, wx1 - wx0, plotH);
      }
    }

    drawGrid(ctx, pad, plotW, plotH);
    drawNiceYAxis(ctx, pad, plotW, plotH, 0, yTop, yOvLabel, 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, xLabel, 6);
    cOv.dataset.xUnit = xLabel;
    cOv.dataset.yUnit = yOvLabel;
    ucmpPlotGeom = { pad, plotW, plotH, xMin, xMax, w, h };

    // Scaled simulation histogram bars + polyline (cyan)
    ctx.fillStyle = "rgba(56, 189, 248, 0.34)";
    for (let i = 0; i < n; i++) {
      const y = my(sim[i] || 0);
      const [e0, e1] = ucmpBinEdges(xs, i);
      const x0 = Math.max(pad.left, mx(e0));
      const x1 = Math.min(pad.left + plotW, mx(e1));
      ctx.fillRect(x0, y, Math.max(1, x1 - x0), Math.max(0, pad.top + plotH - y));
    }
    ctx.strokeStyle = "#38bdf8";
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const px = mx(xs[i]), py = my(sim[i] || 0);
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    }
    ctx.stroke();

    // Measured spectrum polyline + dots (pink)
    ctx.strokeStyle = "#f472b6";
    ctx.fillStyle = "#f472b6";
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    for (let i = 0; i < n; i++) {
      const px = mx(xs[i]), py = my(meas[i] || 0);
      if (i === 0) ctx.moveTo(px, py); else ctx.lineTo(px, py);
    }
    ctx.stroke();
    if (n <= 300) {
      const stepDot = Math.max(1, Math.floor(n / 90));
      for (let i = 0; i < n; i += stepDot) {
        ctx.beginPath();
        ctx.arc(mx(xs[i]), my(meas[i] || 0), 2.1, 0, Math.PI * 2);
        ctx.fill();
      }
    }

    // Photopeak vertical guides
    const drawPeakLine = (pk, col, lbl, row) => {
      if (!pk || !Number.isFinite(pk.position) || pk.position < xMin || pk.position > xMax) return;
      const px = mx(pk.position);
      ctx.save();
      ctx.strokeStyle = col;
      ctx.setLineDash([4, 3]);
      ctx.lineWidth = 1.2;
      ctx.beginPath();
      ctx.moveTo(px, pad.top);
      ctx.lineTo(px, pad.top + plotH);
      ctx.stroke();
      ctx.fillStyle = col;
      ctx.font = "10px monospace";
      const tx = Math.min(pad.left + plotW - 88, Math.max(pad.left + 4, px + 4));
      ctx.fillText(`${lbl} ${pk.position.toFixed(1)}`, tx, pad.top + 12 + row * 12);
      ctx.restore();
    };
    drawPeakLine(cmp.measured_peak, "#f472b6", currentLang === "tr" ? "Ölç" : "Meas", 0);
    drawPeakLine(cmp.simulated_peak, "#38bdf8", "Sim", 1);

    if (lastUserCompare?.synthetic) {
      ctx.save();
      ctx.fillStyle = "rgba(251, 191, 36, 0.92)";
      ctx.font = "bold 10px monospace";
      ctx.textAlign = "right";
      ctx.fillText(currentLang === "tr" ? "SENTETİK (ÖLÇÜM DEĞİL)" : "SYNTHETIC (NOT A MEASUREMENT)", pad.left + plotW - 4, pad.top + 12);
      ctx.restore();
    }
    drawWatermark(ctx, w, h);
  }

  // 2. Residuals Plot: Pull (Measured - Simulated) / sigma [sigma]
  {
    const { ctx, w, h } = prepCanvas(cRes);
    const pad = { left: 58, right: 18, top: 24, bottom: 34 };
    const plotW = Math.max(20, w - pad.left - pad.right);
    const plotH = Math.max(20, h - pad.top - pad.bottom);
    ctx.fillStyle = "#0b111b";
    ctx.fillRect(0, 0, w, h);

    const pAbs = pulls.reduce((m, v) => (Number.isFinite(v) ? Math.max(m, Math.abs(v)) : m), 3.5) * 1.12;
    const pSc = niceScale(-pAbs, pAbs, 5);
    const pLo = pSc.niceMin;
    const pHi = Math.max(pLo + 1, pSc.niceMax);
    const mx = (xv) => pad.left + ((xv - xMin) / xSpan) * plotW;
    const my = (v) => pad.top + plotH - ((v - pLo) / (pHi - pLo)) * plotH;

    drawGrid(ctx, pad, plotW, plotH);
    drawNiceYAxis(ctx, pad, plotW, plotH, pLo, pHi, yResLabel, 5);
    drawNiceXAxis(ctx, pad, plotW, plotH, xMin, xMax, xLabel, 6);
    cRes.dataset.xUnit = xLabel;
    cRes.dataset.yUnit = yResLabel;

    // 0, +/-1 sigma, +/-2 sigma guides
    ctx.save();
    for (const [lvl, col, dash] of [
      [0, "rgba(148,163,184,0.55)", []],
      [1, "rgba(52,211,153,0.45)", [4, 3]],
      [-1, "rgba(52,211,153,0.45)", [4, 3]],
      [2, "rgba(251,191,36,0.42)", [4, 3]],
      [-2, "rgba(251,191,36,0.42)", [4, 3]],
    ]) {
      if (lvl >= pLo && lvl <= pHi) {
        ctx.strokeStyle = col;
        ctx.setLineDash(dash);
        ctx.lineWidth = lvl === 0 ? 1.3 : 1.0;
        ctx.beginPath();
        ctx.moveTo(pad.left, my(lvl));
        ctx.lineTo(pad.left + plotW, my(lvl));
        ctx.stroke();
      }
    }
    ctx.restore();

    const y0 = my(0);
    for (let i = 0; i < n; i++) {
      const pv = pulls[i] || 0;
      if (!Number.isFinite(pv) || pv === 0) continue;
      const [e0, e1] = ucmpBinEdges(xs, i);
      const bx0 = Math.max(pad.left, mx(e0));
      const bx1 = Math.min(pad.left + plotW, mx(e1));
      const spanPx = Math.max(0, bx1 - bx0);
      const inset = Math.min(2, spanPx * 0.14);
      const barW = Math.max(1.2, spanPx - 2 * inset);
      const rx0 = bx0 + inset;
      const py = my(Math.max(pLo, Math.min(pHi, pv)));
      ctx.fillStyle = Math.abs(pv) > 2.5 ? "#ef4444" : "#f59e0b";
      ctx.fillRect(rx0, Math.min(py, y0), barW, Math.max(1, Math.abs(py - y0)));
    }
    drawWatermark(ctx, w, h);
  }
}

async function runUserCompareUi() {
  const statusEl = $("ucmpStatus");
  const gateEl = $("ucmpGateBanner");
  if (!ucmpSelectedFile) {
    if (statusEl) statusEl.textContent = t("ucmpNeedFile");
    if (gateEl) {
      gateEl.classList.remove("hidden");
      gateEl.textContent = t("ucmpNeedFile");
    }
    return;
  }

  let runId = ($("selUcmpRun")?.value || "").trim();
  if (!runId) {
    await loadUserCompareRuns();
    runId = ($("selUcmpRun")?.value || lastRun?.run_id || "").trim();
  }
  if (!runId) {
    if (statusEl) statusEl.textContent = t("ucmpNeedRun");
    if (gateEl) {
      gateEl.classList.remove("hidden");
      gateEl.textContent = t("ucmpNeedRun");
    }
    return;
  }

  const rawBias = ($("inpUcmpBias")?.value ?? "").trim();
  const rawTemp = ($("inpUcmpTemp")?.value ?? "").trim();
  const biasV = rawBias === "" ? null : Number(rawBias);
  const tempC = rawTemp === "" ? null : Number(rawTemp);
  const setup = {
    crystal: ($("inpUcmpCrystal")?.value || "").trim(),
    sensor: ($("inpUcmpSensor")?.value || "").trim(),
    bias_v: biasV != null && Number.isFinite(biasV) ? biasV : null,
    temperature_c: tempC != null && Number.isFinite(tempC) ? tempC : null,
    electronics: ($("inpUcmpElec")?.value || "").trim(),
  };

  const studyRaw = ($("inpUcmpStudyId")?.value || "").trim();
  const payload = {
    file_name: ucmpSelectedFile.name,
    content: ucmpSelectedFile.isBinary ? "" : ucmpSelectedFile.text,
    content_base64: ucmpSelectedFile.isBinary ? ucmpSelectedFile.base64 : null,
    setup,
    run_id: runId,
    normalization: $("selUcmpNorm")?.value || "area",
    align_photopeak: Boolean($("chkUcmpAlign")?.checked),
    dataset_role: $("selUcmpRole")?.value || "sınama",
  };
  if (studyRaw) payload.study_id = studyRaw;

  const btn = $("btnUcmpRun");
  if (btn) {
    btn.disabled = true;
    btn.textContent = t("ucmpBtnRunning");
  }
  if (statusEl) statusEl.textContent = t("ucmpBtnRunning");

  try {
    const res = await fetch("/api/user-compare", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const data = await readJson(res);
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    lastUserCompare = data;
    renderUserCompareResults();
    drawUserComparePlots();
    if (statusEl) {
      const c = data.comparison;
      statusEl.textContent = c
        ? `✓ ${t("ucmpDone")} · ${ucmpSelectedFile.name} vs ${runId} · χ²/ndf = ${Number.isFinite(c.chi2_ndf) ? c.chi2_ndf.toFixed(3) : "—"}`
        : t("ucmpGateClosed");
    }
    setAdvisory(
      data.comparison
        ? `✓ ${t("ucmpLblUserCompare")}: ${ucmpSelectedFile.name} (χ²/ndf=${Number.isFinite(data.comparison.chi2_ndf) ? data.comparison.chi2_ndf.toFixed(3) : "—"})`
        : t("ucmpGateClosed"),
      data.gate && !data.gate.open ? "warn-text" : ""
    );
  } catch (err) {
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("ucmpLblUserCompare") })}: ${err.message}`;
    if (gateEl) {
      gateEl.classList.remove("hidden");
      gateEl.textContent = `${tf("errOf", { what: t("ucmpLblUserCompare") })}: ${err.message}`;
    }
    setAdvisory(`${tf("errOf", { what: t("ucmpLblUserCompare") })}: ${err.message}`, "err-text");
  } finally {
    if (btn) {
      btn.disabled = false;
      btn.textContent = t("ucmpBtnRun");
    }
  }
}

async function exportUserCompareReport(fmt) {
  const rep = lastUserCompare?.comparison_report;
  if (!rep) {
    setAdvisory(t("ucmpExportNeedCompare"), "warn-text");
    return;
  }
  const format = fmt === "html" ? "html" : "json";
  const btnId = format === "html" ? "btnUcmpExportHtml" : "btnUcmpExportJson";
  const btn = $(btnId);
  if (btn) btn.disabled = true;
  try {
    const res = await fetch("/api/comparison-report", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ format, report: rep }),
    });
    if (!res.ok) {
      const errData = await readJson(res).catch(() => ({}));
      throw apiError(errData, `HTTP ${res.status}`);
    }
    const text = await res.text();
    const rawStem = String(rep.inputs?.run_id || ucmpSelectedFile?.name || "comparison")
      .replace(/[^a-zA-Z0-9_-]+/g, "_")
      .replace(/^_+|_+$/g, "") || "comparison";
    const filename = `detforge_comparison_${rawStem}.${format}`;
    const mime = format === "html" ? "text/html;charset=utf-8" : "application/json;charset=utf-8";
    triggerTextDownload(filename, text, mime);
    const msg = format === "html" ? t("ucmpExportedHtml") : t("ucmpExportedJson");
    if ($("ucmpStatus")) $("ucmpStatus").textContent = `✓ ${msg}: ${filename}`;
    setAdvisory(`✓ ${msg} (${filename})`);
  } catch (err) {
    setAdvisory(`${tf("errOf", { what: t("ucmpLblReportExport") })}: ${err.message}`, "err-text");
  } finally {
    if (btn) btn.disabled = !lastUserCompare?.comparison_report;
  }
}

function setupUserCompareInteractions() {
  $("inpUcmpFile")?.addEventListener("change", async (ev) => {
    const f = ev.target?.files?.[0];
    if (!f) return;
    await handleUserCompareFileSelect(f);
    ev.target.value = "";
  });
  $("selUcmpPreset")?.addEventListener("change", (ev) => {
    applyUserCompareSetupPreset(ev.target.value);
  });
  ["inpUcmpCrystal", "inpUcmpSensor", "inpUcmpBias", "inpUcmpTemp", "inpUcmpElec"].forEach((id) => {
    $(id)?.addEventListener("input", () => {
      if ($("selUcmpPreset")) $("selUcmpPreset").value = "custom";
      if ($("ucmpSetupWarn")) { $("ucmpSetupWarn").classList.add("hidden"); $("ucmpSetupWarn").textContent = ""; }
    });
  });
  $("btnUcmpRefreshRuns")?.addEventListener("click", () => loadUserCompareRuns());
  $("btnUcmpRun")?.addEventListener("click", runUserCompareUi);
  $("btnUcmpExportJson")?.addEventListener("click", () => exportUserCompareReport("json"));
  $("btnUcmpExportHtml")?.addEventListener("click", () => exportUserCompareReport("html"));
  $("btnUcmpScale")?.addEventListener("click", () => {
    ucmpLogScale = !ucmpLogScale;
    if ($("btnUcmpScale")) $("btnUcmpScale").textContent = ucmpLogScale ? "Y: Log" : "Y: Lin";
    drawUserComparePlots();
  });
  document.addEventListener("detforge:run-archived", (ev) => {
    loadUserCompareRuns(ev.detail?.run_id);
  });
  document.addEventListener("detforge:project", () => {
    if ($("selUcmpPreset")?.value === "active") applyUserCompareSetupPreset("active");
  });

  const ucmpHover = (x, y, w, h) => {
    const cmp = lastUserCompare?.comparison;
    const g = ucmpPlotGeom;
    if (!cmp?.x?.length || !g) return null;
    if (x < g.pad.left || x > w - g.pad.right || y < g.pad.top || y > h - g.pad.bottom) return null;
    const frac = (x - g.pad.left) / Math.max(1, w - g.pad.left - g.pad.right);
    const xv = g.xMin + frac * (g.xMax - g.xMin);
    const idx = ucmpNearestIndex(cmp.x, xv);
    if (idx < 0) return null;
    const u = cmp.x_unit || "ch";
    const m = cmp.measured?.[idx];
    const s = cmp.simulated?.[idx];
    const r = cmp.residuals?.[idx] ?? (m != null && s != null ? m - s : null);
    const p = cmp.pull?.[idx];
    return `x = ${ucmpFx(cmp.x[idx], 2)} ${u}\n${currentLang === "tr" ? "Ölçüm" : "Meas"} = ${ucmpFx(m, 1)}\nSim = ${ucmpFx(s, 1)}\n${currentLang === "tr" ? "Artık (Ölçüm−Sim)" : "Resid (Meas−Sim)"} = ${ucmpFx(r, 1)}\nPull = ${ucmpFx(p, 2)} σ`;
  };
  attachHoverTooltip("canvasUcmpOverlay", ucmpHover);
  attachHoverTooltip("canvasUcmpResid", ucmpHover);
}

// === Uncertainty Budget (UQ.2, experimental) inside MCA & Optimizasyon & UQ tabs ===
const UQ_BUDGET_PRESETS = {
  energy_fwhm: {
    counts: 10000,
    params: [
      { name: "sensor_gain", unit: "", nominal: 1.7e6, unc: 1.7e5, dist: "normal", source: "datasheet" },
      { name: "excess_noise_factor", unit: "", nominal: 1.18, unc: 0.04, dist: "normal", source: "" },
      { name: "r_intrinsic_pct", unit: "%", nominal: 4.2, unc: 0.3, dist: "normal", source: "user" },
      { name: "mean_charge_pc", unit: "pC", nominal: 553.95, unc: 16.0, dist: "normal", source: "user" },
      { name: "baseline_noise_rms_mv", unit: "mV", nominal: 0.024, unc: 0.005, dist: "uniform", source: "user" },
    ],
  },
  lce: {
    counts: 20000,
    params: [
      { name: "reflectivity", unit: "", nominal: 0.94, unc: 0.03, dist: "uniform", source: "datasheet" },
      { name: "coupling_eff", unit: "", nominal: 0.88, unc: 0.04, dist: "normal", source: "" },
      { name: "area_fraction", unit: "", nominal: 0.92, unc: 0.02, dist: "uniform", source: "user" },
      { name: "atten_length_mm", unit: "mm", nominal: 400.0, unc: 40.0, dist: "normal", source: "datasheet" },
      { name: "length_mm", unit: "mm", nominal: 20.0, unc: 0.2, dist: "uniform", source: "user" },
    ],
  },
  ctr: {
    counts: 3000,
    params: [
      { name: "n_pe", unit: "p.e.", nominal: 1500.0, unc: 120.0, dist: "normal", source: "user" },
      { name: "sptr_ps", unit: "ps", nominal: 90.0, unc: 10.0, dist: "normal", source: "datasheet" },
      { name: "tau_rise_ns", unit: "ns", nominal: 0.07, unc: 0.015, dist: "uniform", source: "" },
      { name: "tau_decay_ns", unit: "ns", nominal: 40.0, unc: 2.0, dist: "normal", source: "datasheet" },
      { name: "elec_jitter_ps", unit: "ps", nominal: 30.0, unc: 5.0, dist: "triangular", source: "user" },
    ],
  },
  efficiency: {
    counts: 10000,
    params: [
      { name: "geom_eff", unit: "", nominal: 0.25, unc: 0.02, dist: "normal", source: "user" },
      { name: "mu_per_cm", unit: "cm⁻¹", nominal: 0.87, unc: 0.015, dist: "normal", source: "datasheet" },
      { name: "thickness_cm", unit: "cm", nominal: 2.0, unc: 0.05, dist: "uniform", source: "user" },
      { name: "photofraction", unit: "", nominal: 0.32, unc: 0.02, dist: "normal", source: "" },
      { name: "live_fraction", unit: "", nominal: 0.98, unc: 0.01, dist: "uniform", source: "assumption" },
    ],
  },
};

function uqBudgetFmtVal(v, digits = 3) {
  const n = strictFiniteNumber(v);
  if (n == null) return "—";
  const a = Math.abs(n);
  if (a > 0 && (a >= 1e5 || a < 1e-3)) return n.toExponential(2);
  return n.toFixed(digits);
}

// null/undefined/NaN-safe toFixed (Number(null) is 0, which would show a false value).
function uqFx(v, digits = 2) {
  const n = strictFiniteNumber(v);
  return n == null ? "—" : n.toFixed(digits);
}

function uqBudgetDemoOn() {
  return Boolean($("chkUqBudgetDemo")?.checked);
}

function uqBudgetHasRunSource(obs) {
  if (obs === "energy_fwhm") return Boolean(lastRun?.report?.analysis?.mca?.fit);
  if (obs === "lce") return Boolean(lastOptics);
  if (obs === "ctr") return Boolean(lastCoinc?.tof_fit);
  return false;
}

function renderUqBudgetParamRows(obsKey, rowsOverride = null) {
  const tb = $("uqBudgetParamBody");
  if (!tb) return;
  const preset = UQ_BUDGET_PRESETS[obsKey] || UQ_BUDGET_PRESETS.energy_fwhm;
  // Presets are DEMO values: they are only shown when demo input is explicitly selected.
  const rows = rowsOverride || (uqBudgetDemoOn() ? preset.params : []);
  if (!rowsOverride && uqBudgetDemoOn() && $("numUqBudgetCounts")) {
    $("numUqBudgetCounts").value = String(preset.counts);
  }
  if (!rows.length) {
    tb.innerHTML = `<tr class="uq-empty-row"><td colspan="5" class="muted" style="text-align:center; padding:8px;">${escapeHtml(t("uqEmptyParams"))}</td></tr>`;
    return;
  }
  tb.innerHTML = rows
    .map((r) => {
      const unitBadge = r.unit ? ` <span class="muted">[${escapeHtml(r.unit)}]</span>` : "";
      const selDist = (d) => (r.dist === d ? "selected" : "");
      const selSrc = (s) => (r.source === s ? "selected" : "");
      const nomNum = strictFiniteNumber(r.nominal);
      const uncNum = strictFiniteNumber(r.unc);
      const nomV = r.nominalRaw !== undefined ? r.nominalRaw : (nomNum != null ? String(nomNum) : "");
      const uncV = r.uncRaw !== undefined ? r.uncRaw : (uncNum != null ? String(uncNum) : "");
      return `<tr data-uq-param="${escapeHtml(r.name)}" data-uq-unit="${escapeHtml(r.unit || "")}">
        <td><strong>${escapeHtml(uqFormatParamName(r.name))}</strong>${unitBadge}<div class="small muted"><code>${escapeHtml(r.name)}</code></div></td>
        <td><input type="number" step="any" class="uq-inp-nom" value="${escapeHtml(nomV)}" style="width:92px;" /></td>
        <td><input type="number" step="any" class="uq-inp-unc" value="${escapeHtml(uncV)}" style="width:82px;" /></td>
        <td>
          <select class="uq-sel-dist">
            <option value="normal" ${selDist("normal")}>${escapeHtml(t("uqDistNormal"))}</option>
            <option value="uniform" ${selDist("uniform")}>${escapeHtml(t("uqDistUniform"))}</option>
            <option value="triangular" ${selDist("triangular")}>${escapeHtml(t("uqDistTriangular"))}</option>
          </select>
        </td>
        <td>
          <select class="uq-sel-src">
            <option value="datasheet" ${selSrc("datasheet")}>${escapeHtml(t("uqSrcDatasheet"))}</option>
            <option value="user" ${selSrc("user")}>${escapeHtml(t("uqSrcUser"))}</option>
            <option value="assumption" ${selSrc("assumption")}>${escapeHtml(t("uqSrcAssumption"))}</option>
            <option value="" ${selSrc("")}>${escapeHtml(t("uqSrcUnspecified"))}</option>
          </select>
        </td>
      </tr>`;
    })
    .join("");
}

// Lenient reader: keeps every row (raw strings included) so a re-render never drops a bad row.
function readUqBudgetRowsFromTable() {
  const tb = $("uqBudgetParamBody");
  if (!tb) return [];
  const rows = [];
  tb.querySelectorAll("tr[data-uq-param]").forEach((tr) => {
    const name = tr.dataset.uqParam;
    if (!name) return;
    const nominalRaw = tr.querySelector(".uq-inp-nom")?.value ?? "";
    const uncRaw = tr.querySelector(".uq-inp-unc")?.value ?? "";
    const nominalNum = strictFiniteNumber(nominalRaw);
    const uncNum = strictFiniteNumber(uncRaw);
    rows.push({
      name,
      unit: tr.dataset.uqUnit || "",
      nominalRaw,
      uncRaw,
      nominal: nominalNum == null ? NaN : nominalNum,
      unc: uncNum == null ? NaN : uncNum,
      dist: tr.querySelector(".uq-sel-dist")?.value || "normal",
      source: tr.querySelector(".uq-sel-src")?.value ?? "",
    });
  });
  return rows;
}

// Strict validation: bad/negative nominal, bad uncertainty or rho are errors, never silently clipped.
function validateUqInputs(rows, rhoRawStr) {
  const errors = [];
  for (const r of rows) {
    const nom = strictFiniteNumber(r.nominal);
    const unc = strictFiniteNumber(r.unc);
    if (nom == null || nom < 0) errors.push(tf("uqErrNominal", { name: r.name }));
    if (unc == null || unc < 0) errors.push(tf("uqErrUnc", { name: r.name }));
  }
  const rhoNum = strictFiniteNumber(rhoRawStr);
  const rho = rhoNum == null ? NaN : rhoNum;
  if (!Number.isFinite(rho) || rho < 0 || rho > 0.95) errors.push(t("uqErrRho"));
  if (!rows.length) errors.push(t("uqErrNoRows"));
  return { errors, rho };
}

function refreshUqBudgetLabels() {
  renderResolutionBudget();
  const obs = $("selUqBudgetObs")?.value || "energy_fwhm";
  const curRows = readUqBudgetRowsFromTable();
  if (curRows.length) renderUqBudgetParamRows(obs, curRows);
  else renderUqBudgetParamRows(obs);
  if (lastUqBudget) renderUqBudgetResults();
}

// Input rows for an observable from the active run. Returns null when no run/fit exists
// (nothing is invented: rows not taken from the run carry the "assumption" source label).
function uqRowsFromActiveRun(obs, ctx = null) {
  const run = ctx && "run" in ctx ? ctx.run : lastRun;
  const catalog = ctx && "catalog" in ctx ? ctx.catalog : (appState?.catalog || []);
  const proj = ctx && "project" in ctx ? ctx.project : project;
  const budget = ctx && "budget" in ctx ? ctx.budget : lastBudget;
  const optics = ctx && "optics" in ctx ? ctx.optics : lastOptics;
  const coinc = ctx && "coinc" in ctx ? ctx.coinc : lastCoinc;
  if (obs === "energy_fwhm" && run?.report?.analysis?.mca?.fit) {
    const a = run.report.analysis;
    const sObj = catalog.find((c) => c.id === proj?.sensor?.component_id);
    const gain = strictFiniteNumber(sObj?.parameters?.gain);
    if (gain == null || gain <= 0) return { error: "uqSyncNoGain" };
    const enf = sObj?.category === "pmt" ? 1.25 : 1.18;
    const rows = [
      { name: "sensor_gain", unit: "", nominal: gain, unc: Number((gain * 0.10).toPrecision(3)), dist: "normal", source: "datasheet" },
      { name: "excess_noise_factor", unit: "", nominal: enf, unc: 0.04, dist: "normal", source: "assumption" },
    ];
    const rIntrRaw = strictFiniteNumber(budget?.r_intrinsic_pct);
    if (rIntrRaw != null) {
      const rIntr = Math.max(0.0, rIntrRaw);
      rows.push({ name: "r_intrinsic_pct", unit: "%", nominal: Number(rIntr.toFixed(3)), unc: Number(Math.max(0.1, rIntr * 0.08).toFixed(3)), dist: "normal", source: "user" });
    }
    const q = strictFiniteNumber(a.mean_charge_pc);
    const nz = strictFiniteNumber(a.baseline_noise_rms_mv);
    if (q != null) rows.push({ name: "mean_charge_pc", unit: "pC", nominal: Number(q.toFixed(3)), unc: Number(Math.max(0.01, Math.abs(q) * 0.03).toFixed(3)), dist: "normal", source: "user" });
    if (nz != null) rows.push({ name: "baseline_noise_rms_mv", unit: "mV", nominal: Number(nz.toFixed(4)), unc: Number(Math.max(0.001, Math.abs(nz) * 0.10).toFixed(4)), dist: "uniform", source: "user" });
    const cnt = strictFiniteNumber(a.mca.total_counts);
    return { rows, counts: cnt != null && cnt > 0 ? Math.round(cnt) : null };
  }
  if (obs === "lce" && optics) {
    const hs = opticsHalfSizes();
    const lenMm = Number((hs[2] * 2).toFixed(2));
    const rows = UQ_BUDGET_PRESETS.lce.params.map((r) => (r.name === "length_mm"
      ? { ...r, nominal: lenMm, source: "user" }
      : { ...r, source: "assumption" }));
    const em = strictFiniteNumber(optics.emitted);
    return { rows, counts: em != null && em > 0 ? Math.round(em) : null };
  }
  if (obs === "ctr" && coinc?.tof_fit) {
    const nPe = strictFiniteNumber(budget?.estimated_n_pe);
    const rows = UQ_BUDGET_PRESETS.ctr.params.map((r) => (r.name === "n_pe" && nPe != null && nPe > 0
      ? { ...r, nominal: Math.max(50, Math.round(nPe)), unc: Math.max(10, Math.round(nPe * 0.08)), source: "user" }
      : { ...r, source: "assumption" }));
    const tc = strictFiniteNumber(coinc.true_coincidences);
    return { rows, counts: tc != null && tc > 0 ? Math.round(tc) : null };
  }
  return null;
}

// Late-bound through `window` so the Playwright smoke can wrap it and observe the sync-before-fetch order.
function syncUqBudgetFromActiveRun() {
  const hook = window.syncUqBudgetFromActiveRun;
  if (syncUqHookBusy || !hook || hook === syncUqBudgetFromActiveRun) return syncUqBudgetFromActiveRunImpl();
  syncUqHookBusy = true;
  const done = () => {
    syncUqHookBusy = false;
  };
  let out;
  try {
    out = hook();
  } catch (err) {
    done();
    throw err;
  }
  if (out && typeof out.then === "function") out.then(done, done);
  else done();
  return out;
}
let syncUqHookBusy = false;
window.syncUqBudgetFromActiveRun = syncUqBudgetFromActiveRun;
function syncUqBudgetFromActiveRunImpl() {
  const obs = $("selUqBudgetObs")?.value || "energy_fwhm";
  const statusEl = $("uqBudgetStatus");
  const r = uqRowsFromActiveRun(obs);
  if (r && r.error) {
    if (statusEl) statusEl.textContent = t(r.error);
    return false;
  }
  if (!r) {
    renderUqBudgetParamRows(obs, uqBudgetDemoOn() ? null : []);
    if (statusEl) statusEl.textContent = t("uqNoRunToSync");
    return false;
  }
  if ($("chkUqBudgetDemo")) $("chkUqBudgetDemo").checked = false;
  if (r.counts != null && $("numUqBudgetCounts")) $("numUqBudgetCounts").value = String(r.counts);
  renderUqBudgetParamRows(obs, r.rows);
  if (statusEl) statusEl.textContent = t("uqSyncedFromRun");
  return true;
}

function uqBudgetDemoNote() {
  return t("uqDemoTag");
}

function renderUqBudgetResults() {
  const metEl = $("uqBudgetMetrics");
  const banEl = $("uqBudgetSourceBanner");
  const demoEl = $("uqBudgetDemoBanner");
  const tb = $("uqBudgetResultBody");
  if (!metEl || !tb) return;
  const b = lastUqBudget;
  const isDemo = Boolean(b && b.demo_input);
  if (demoEl) {
    demoEl.classList.toggle("hidden", !isDemo);
    demoEl.textContent = isDemo ? t("uqDemoBanner") : "";
  }
  if ($("btnUqBudgetExportJson")) $("btnUqBudgetExportJson").disabled = !b;
  if ($("btnUqBudgetExportPng")) $("btnUqBudgetExportPng").disabled = !b;
  if (!b) {
    metEl.innerHTML = "";
    if (banEl) banEl.classList.add("hidden");
    tb.innerHTML = `<tr><td colspan="6" class="muted" style="text-align:center; padding:8px;">${escapeHtml(t("uqEmptyTable"))}</td></tr>`;
    return;
  }
  const unit = b.unit || "";
  const uSuffix = unit ? ` ${unit}` : "";
  const obsLbl = currentLang === "tr" ? b.observable_label_tr : b.observable_label_en;
  const digits = Math.abs(Number(b.nominal)) >= 100 ? 1 : 2;
  const relNum = strictFiniteNumber(b.relative_total_pct);
  const relStr = relNum != null ? ` · ±${uqFx(relNum, 2)}%` : "";
  const demoTag = isDemo ? ` [${escapeHtml(uqBudgetDemoNote())}]` : "";

  const srcCounts = { datasheet: 0, user: 0, assumption: 0 };
  for (const p of (b.parameters || [])) {
    if (p.source === "datasheet") srcCounts.datasheet += 1;
    else if (p.source === "user") srcCounts.user += 1;
    else srcCounts.assumption += 1;
  }

  if (banEl) {
    banEl.classList.remove("hidden", "ucmp-banner-ok", "ucmp-banner-synth", "ucmp-banner-info");
    if ((b.assumption_count || 0) > 0) {
      banEl.classList.add("ucmp-banner-synth");
      banEl.textContent = tf("uqBannerAssumed", {
        assumed: b.assumption_count,
        unspec: b.unspecified_source_count || 0,
      });
    } else {
      banEl.classList.add("ucmp-banner-ok");
      banEl.textContent = t("uqBannerVerified");
    }
  }

  const ci68 = Array.isArray(b.ci68) ? b.ci68 : [null, null];
  const ci95 = Array.isArray(b.ci95) ? b.ci95 : [null, null];
  metEl.innerHTML = `
    <div class="metric-card">
      <span>${escapeHtml(t("uqKpiResult"))} (${escapeHtml(obsLbl)})${demoTag}</span>
      <strong>${uqFx(b.nominal, digits)} ± ${uqFx(b.total_sigma, digits)}${escapeHtml(uSuffix)}</strong>
      <small>μ = ${uqFx(b.mean, digits)}${escapeHtml(uSuffix)}${relStr} · N=${escapeHtml(String(b.n_samples ?? "—"))} (${escapeHtml(String(b.sampling ?? "—"))})</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("uqKpiCi"))}</span>
      <strong>[${uqFx(ci95[0], digits)}, ${uqFx(ci95[1], digits)}]${escapeHtml(uSuffix)}</strong>
      <small>68%: [${uqFx(ci68[0], digits)}, ${uqFx(ci68[1], digits)}]${escapeHtml(uSuffix)}</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("uqKpiDecomp"))}</span>
      <strong>${uqFx(b.statistical?.share_of_total_pct, 1)}% / ${uqFx(b.parameter_share_of_total_pct, 1)}%</strong>
      <small>${escapeHtml(t("uqSrcStat"))}: ±${uqFx(b.statistical?.sigma, digits)}${escapeHtml(uSuffix)} · Param: ±${uqFx(b.parameter_sigma, digits)}${escapeHtml(uSuffix)}</small>
    </div>
    <div class="metric-card">
      <span>${escapeHtml(t("uqKpiDominant"))}</span>
      <strong>${escapeHtml(uqFormatParamName(b.dominant_contributor))}</strong>
      <small>${escapeHtml(t("uqSrcDatasheet"))}: ${srcCounts.datasheet} · ${escapeHtml(t("uqSrcUser"))}: ${srcCounts.user} · ${escapeHtml(t("uqSrcAssumption"))}: ${srcCounts.assumption}</small>
    </div>`;

  const items = uqBudgetContributorsSorted(b);
  tb.innerHTML = items
    .map((it, idx) => {
      const cls = uqSourceClass(it.sourceKey);
      const srcTxt = uqSourceLabel(it);
      const sobolTxt = it.isStat ? "—" : `${uqFx(it.sobol_first, 2)} / ${uqFx(it.sobol_total, 2)}`;
      return `<tr>
        <td>${idx + 1}</td>
        <td><strong>${escapeHtml(it.displayName)}</strong></td>
        <td><span class="uq-src-badge ${cls}">${escapeHtml(srcTxt)}</span></td>
        <td>${sobolTxt}</td>
        <td>±${uqBudgetFmtVal(it.sigma, digits)}${escapeHtml(uSuffix)}</td>
        <td><strong>${uqFx(it.share_of_total_pct, 1)}%</strong></td>
      </tr>`;
    })
    .join("");
}

function drawUqBudgetBarChart() {
  const c = $("canvasUqBudgetBars");
  if (!c) return;
  const xLabel = t("uqAxisShare");
  const yLabel = t("uqAxisContrib");
  c.dataset.xUnit = xLabel;
  c.dataset.yUnit = yLabel;

  const { ctx, w, h } = prepCanvas(c);
  ctx.fillStyle = "#0b111b";
  ctx.fillRect(0, 0, w, h);

  const b = lastUqBudget;
  const items = uqBudgetContributorsSorted(b);
  if (!b || !items.length) {
    // Empty state: no grid/axis (an axis would look like data); only the hint text.
    uqBudgetBarGeom = null;
    c.dataset.empty = "1";
    c.dataset.demo = "0";
    c.dataset.demoLabel = "";
    ctx.fillStyle = "#94a3b8";
    ctx.font = "12px monospace";
    ctx.textAlign = "center";
    ctx.fillText(t("uqEmptyChart"), w * 0.5, h * 0.5);
    ctx.textAlign = "left";
    drawWatermark(ctx, w, h);
    return;
  }
  c.dataset.empty = "0";

  const leftPad = Math.max(110, Math.min(175, Math.round(w * 0.30)));
  const rightPad = Math.max(125, Math.min(185, Math.round(w * 0.31)));
  const isDemo = Boolean(b.demo_input);
  c.dataset.demo = isDemo ? "1" : "0";
  c.dataset.demoLabel = isDemo ? uqBudgetDemoNote() : "";
  const pad = { left: leftPad, right: rightPad, top: isDemo ? 32 : 18, bottom: 34 };
  const plotW = Math.max(40, w - pad.left - pad.right);
  const plotH = Math.max(30, h - pad.top - pad.bottom);

  const maxShare = items.reduce((m, it) => Math.max(m, Number(it.share_of_total_pct) || 0), 10);
  const xMax = maxShare > 60 ? 100 : Math.min(100, Math.ceil(maxShare / 10) * 10 + 10);

  drawGrid(ctx, pad, plotW, plotH);
  drawNiceXAxis(ctx, pad, plotW, plotH, 0, xMax, xLabel, 5);

  const shown = items.slice(0, 10);
  const rowH = plotH / Math.max(1, shown.length);
  const barH = Math.max(10, Math.min(22, rowH * 0.62));
  const unit = b.unit || "";
  const uSuffix = unit ? ` ${unit}` : "";
  const digits = Math.abs(Number(b.nominal)) >= 100 ? 1 : 2;
  uqBudgetBarGeom = { pad, plotW, plotH, items: shown, rowH, unit: uSuffix, digits };

  if (isDemo) {
    ctx.save();
    ctx.fillStyle = "rgba(251, 191, 36, 0.95)";
    ctx.font = "bold 11px monospace";
    ctx.textAlign = "left";
    ctx.fillText(`⚠ ${uqBudgetDemoNote().toUpperCase()}`, pad.left, 14);
    ctx.restore();
  }

  ctx.font = "11px monospace";
  shown.forEach((it, idx) => {
    const yMid = pad.top + (idx + 0.5) * rowH;
    const share = Math.max(0, Math.min(xMax, Number(it.share_of_total_pct) || 0));
    const bw = Math.max(2, (share / xMax) * plotW);
    const col = uqSourceColor(it.sourceKey);

    ctx.fillStyle = "rgba(148, 163, 184, 0.08)";
    ctx.fillRect(pad.left, yMid - barH / 2, plotW, barH);

    ctx.fillStyle = col;
    ctx.fillRect(pad.left, yMid - barH / 2, bw, barH);

    const maxChars = Math.max(12, Math.floor((pad.left - 14) / 6.7));
    const lbl = it.displayName.length > maxChars ? `${it.displayName.slice(0, maxChars - 1)}…` : it.displayName;
    ctx.fillStyle = "#e2e8f0";
    ctx.textAlign = "right";
    ctx.fillText(lbl, pad.left - 8, yMid + 4);

    ctx.textAlign = "left";
    const srcShort = currentLang === "tr"
      ? (it.isStat ? I18N.tr.uqSrcStat : (it.source_label_tr || I18N.tr.uqSrcAssumption))
      : (it.isStat ? I18N.en.uqSrcStat : (it.source_label_en || I18N.en.uqSrcAssumption));
    const rightTxt = `${uqFx(it.share_of_total_pct, 1)}% (±${uqFx(it.sigma, digits)}${uSuffix}) · ${srcShort}`;
    ctx.fillStyle = col;
    ctx.fillText(rightTxt, pad.left + plotW + 6, yMid + 4);
  });
  ctx.textAlign = "left";
  drawWatermark(ctx, w, h);
}

// Build the request payload from the table. Pure (no DOM writes) so it can be tested.
// The energy "resolution_budget" base and `parameters` come from the SAME source: table rows win,
// run/demo values only fill rows that are absent from the table.
function buildUqBudgetPayload(obs, rows, opts) {
  const { sampling, nSamples, statCounts, rho, demo, run, sensorObj } = opts;
  const parameters = rows.map((r) => {
    const dto = { name: r.name, unit: r.unit, nominal: r.nominal, distribution: r.dist };
    if (r.dist === "normal") dto.sigma = r.unc;
    else dto.half_width = r.unc;
    if (r.source) dto.source = r.source;
    return dto;
  });
  const payload = { observable: obs, sampling, n_samples: nSamples, rho, parameters };
  if (statCounts >= 1) payload.statistical_counts = statCounts;
  if (obs === "energy_fwhm") {
    payload.model = "resolution_budget";
    const pick = (name, fb) => {
      const r = rows.find((x) => x.name === name);
      return r ? r.nominal : fb;
    };
    if (demo) {
      payload.resolution_budget = {
        total_resolution_pct: 6.75,
        photopeak_mv: pick("photopeak_mv", 1757.7),
        baseline_noise_rms_mv: pick("baseline_noise_rms_mv", 0.024),
        mean_charge_pc: pick("mean_charge_pc", 553.95),
        sensor_gain: pick("sensor_gain", 1.7e6),
        excess_noise_factor: pick("excess_noise_factor", 1.18),
      };
    } else {
      const a = run?.report?.analysis;
      const fit = a?.mca?.fit;
      payload.resolution_budget = {
        total_resolution_pct: fit?.resolution_pct,
        photopeak_mv: pick("photopeak_mv", fit?.mean_mv),
        baseline_noise_rms_mv: pick("baseline_noise_rms_mv", a?.baseline_noise_rms_mv),
        mean_charge_pc: pick("mean_charge_pc", a?.mean_charge_pc),
        sensor_gain: pick("sensor_gain", strictFiniteNumber(sensorObj?.parameters?.gain)),
        excess_noise_factor: pick("excess_noise_factor", sensorObj?.category === "pmt" ? 1.25 : 1.18),
      };
    }
  }
  return payload;
}

async function runUqBudgetUi(opts = {}) {
  const btn = $("btnRunUqBudget");
  const statusEl = $("uqBudgetStatus");
  const syncFirst = Boolean(opts && opts.syncFirst);
  const forceSync = Boolean(opts && opts.forceSync);
  if (uqBudgetInFlight) {
    // Never drop the latest request: queue it (and any sync-before-run requirement) until current ends.
    uqBudgetPending = true;
    if (syncFirst) uqBudgetPendingSync = true;
    if (forceSync) uqBudgetPendingForceSync = true;
    return;
  }

  uqBudgetInFlight = true;
  try {
    if (syncFirst && (forceSync || !uqBudgetDemoOn())) {
      const synced = await syncUqBudgetFromActiveRun();
      if (forceSync && !synced) return;
    }

    const obs = $("selUqBudgetObs")?.value || "energy_fwhm";
    const demo = uqBudgetDemoOn();
    if (!demo) {
      if (!uqBudgetHasRunSource(obs)) {
        if (statusEl) statusEl.textContent = t("uqNoSource");
        return;
      }
      if (!readUqBudgetRowsFromTable().length) {
        await syncUqBudgetFromActiveRun();
      }
    }
    const sampling = $("selUqBudgetSampling")?.value || "sobol";
    const nSamples = Math.max(64, Math.min(16384, Math.round(Number($("numUqBudgetSamples")?.value) || 2048)));
    const statCounts = Math.round(Number($("numUqBudgetCounts")?.value) || 0);

    const rows = readUqBudgetRowsFromTable();
    const { errors, rho } = validateUqInputs(rows, $("numUqBudgetRho")?.value);
    if (errors.length) {
      const msg = errors.join(" ");
      if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("uqLblBudget") })}: ${msg}`;
      setAdvisory(`${tf("errOf", { what: t("uqLblBudget") })}: ${msg}`, "err-text");
      return;
    }

    const sObj = (appState?.catalog || []).find((c) => c.id === project?.sensor?.component_id);
    const payload = buildUqBudgetPayload(obs, rows, { sampling, nSamples, statCounts, rho, demo, run: lastRun, sensorObj: sObj });

    if (btn) {
      btn.disabled = true;
      btn.textContent = t("uqBtnRunning");
    }
    if (statusEl) statusEl.textContent = t("uqBtnRunning");

    const res = await fetch("/api/uncertainty-budget", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const data = await readJson(res);
    if (!res.ok) throw apiError(data, `HTTP ${res.status}`);
    data.demo_input = demo;
    if (demo) data.demo_note = "demo input, not a measurement";
    lastUqBudget = data;
    renderUqBudgetResults();
    drawUqBudgetBarChart();
    const obsLbl = currentLang === "tr" ? data.observable_label_tr : data.observable_label_en;
    const unit = data.unit ? ` ${data.unit}` : "";
    const digits = Math.abs(Number(data.nominal)) >= 100 ? 1 : 2;
    if (statusEl) {
      statusEl.textContent = `✓ ${t("uqDone")} · ${obsLbl}: ${uqFx(data.nominal, digits)} ± ${uqFx(data.total_sigma, digits)}${unit}${demo ? ` [${uqBudgetDemoNote()}]` : ""}`;
    }
  } catch (err) {
    if (statusEl) statusEl.textContent = `${tf("errOf", { what: t("uqLblBudget") })}: ${err.message}`;
    setAdvisory(`${tf("errOf", { what: t("uqLblBudget") })}: ${err.message}`, "err-text");
  } finally {
    uqBudgetInFlight = false;
    if (btn) {
      btn.disabled = false;
      btn.textContent = t("uqBtnRun");
    }
    if (uqBudgetPending) {
      const nextSync = uqBudgetPendingSync;
      const nextForce = uqBudgetPendingForceSync;
      uqBudgetPending = false;
      uqBudgetPendingSync = false;
      uqBudgetPendingForceSync = false;
      runUqBudgetUi({ syncFirst: nextSync, forceSync: nextForce });
    }
  }
}

// Open the Opt&UQ tab (or jump from MCA): synchronise from the active run FIRST, then compute.
function uqBudgetSyncThenRun(opts = {}) {
  return runUqBudgetUi({ syncFirst: true, forceSync: Boolean(opts && opts.forceSync) });
}

function exportUqBudgetJson() {
  const b = lastUqBudget;
  if (!b) return;
  const out = { ...b };
  if (b.demo_input) out.demo_note = "demo input, not a measurement";
  triggerTextDownload(`detforge_uncertainty_budget${b.demo_input ? "_DEMO" : ""}.json`, JSON.stringify(out, null, 2), "application/json;charset=utf-8");
}

function setupUqBudgetInteractions() {
  const reloadInputs = () => {
    const obs = $("selUqBudgetObs")?.value || "energy_fwhm";
    if (uqBudgetDemoOn()) renderUqBudgetParamRows(obs);
    else if (!syncUqBudgetFromActiveRun()) renderUqBudgetParamRows(obs, []);
    if (lastUqBudget) drawUqBudgetBarChart();
  };
  $("selUqBudgetObs")?.addEventListener("change", reloadInputs);
  $("chkUqBudgetDemo")?.addEventListener("change", reloadInputs);
  $("btnUqBudgetSync")?.addEventListener("click", () => {
    syncUqBudgetFromActiveRun();
  });
  $("btnUqBudgetReset")?.addEventListener("click", () => {
    if ($("chkUqBudgetDemo")) $("chkUqBudgetDemo").checked = true;
    renderUqBudgetParamRows($("selUqBudgetObs")?.value || "energy_fwhm");
  });
  $("btnRunUqBudget")?.addEventListener("click", () => runUqBudgetUi());
  $("btnUqBudgetExportJson")?.addEventListener("click", exportUqBudgetJson);
  $("btnUqBudgetExportPng")?.addEventListener("click", () => {
    if (lastUqBudget) exportCanvasPng("canvasUqBudgetBars", `detforge_uncertainty_budget${lastUqBudget.demo_input ? "_DEMO" : ""}.png`);
  });
  $("btnMcaOpenUqBudget")?.addEventListener("click", () => {
    if ($("selUqBudgetObs")) $("selUqBudgetObs").value = "energy_fwhm";
    activateTab("optuq");
    uqBudgetSyncThenRun({ forceSync: Boolean(lastRun?.report?.analysis?.mca?.fit) });
    requestAnimationFrame(() => {
      $("uqBudgetCard")?.scrollIntoView({ behavior: "smooth", block: "start" });
    });
  });

  attachHoverTooltip("canvasUqBudgetBars", (x, y) => {
    const g = uqBudgetBarGeom;
    if (!g || !g.items?.length) return null;
    if (y < g.pad.top || y > g.pad.top + g.plotH) return null;
    const idx = Math.floor((y - g.pad.top) / g.rowH);
    const it = g.items[idx];
    if (!it) return null;
    const srcTxt = uqSourceLabel(it);
    const lines = [
      it.displayName,
      `${t("uqColShare")}: ${uqFx(it.share_of_total_pct, 2)}%`,
      `±σ: ${uqFx(it.sigma, g.digits)}${g.unit}`,
      `${t("uqColSourceShort")}: ${srcTxt}`,
    ];
    if (!it.isStat) {
      lines.push(`Sobol S₁=${uqFx(it.sobol_first, 3)}, S_T=${uqFx(it.sobol_total, 3)}`);
    }
    if (lastUqBudget?.demo_input) lines.push(`⚠ ${uqBudgetDemoNote()}`);
    return lines.join("\n");
  });
}

// ---- Validation Status View (YN.3, read-only JSON) ----
function valStatusVerdictRank(verdict) {
  if (verdict === "FAIL") return 0;
  if (verdict === "NOT_EVALUATED") return 1;
  if (verdict === "UNREADABLE") return 2;
  return 3;
}

function valStatusVerdictBadge(verdict, readable) {
  if (readable === false || verdict === "UNREADABLE") {
    return `<span class="valst-badge valst-pill-unreadable">${escapeHtml(t("valStUnreadable"))}</span>`;
  }
  if (verdict === "FAIL") {
    return `<span class="valst-badge valst-pill-fail">FAIL</span>`;
  }
  if (verdict === "NOT_EVALUATED") {
    return `<span class="valst-badge valst-pill-noteval">NOT_EVALUATED</span>`;
  }
  if (verdict === "PASS") {
    return `<span class="valst-badge valst-pill-pass">PASS</span>`;
  }
  return `<span class="valst-badge valst-pill-unreadable">${escapeHtml(t("valStUnreadable"))}</span>`;
}

function valStatusSplitBadge(role) {
  if (role === "independent_validation") {
    return `<span class="valst-badge valst-split-indep">${escapeHtml(t("valStSplitIndep"))}</span>`;
  }
  if (role === "calibration_data") {
    return `<span class="valst-badge valst-split-calib">${escapeHtml(t("valStSplitCalib"))}</span>`;
  }
  if (role === "mixed_calib_and_holdout") {
    return `<span class="valst-badge valst-split-mixed">${escapeHtml(t("valStSplitMixed"))}</span>`;
  }
  if (role === "code_or_analytic") {
    return `<span class="valst-badge valst-split-code">${escapeHtml(t("valStSplitCode"))}</span>`;
  }
  if (role === "unknown") {
    return `<span class="valst-badge valst-blind-unknown">${escapeHtml(t("valStBlindUnknown"))}</span>`;
  }
  return `<span class="valst-badge valst-pill-unreadable">${escapeHtml(t("valStUnreadable"))}</span>`;
}

function valStatusBlindBadge(status, note) {
  const ttl = note ? ` title="${escapeHtml(note)}"` : "";
  if (status === "blind") {
    return `<span class="valst-badge valst-blind-yes"${ttl}>${escapeHtml(t("valStBlindYes"))}</span>`;
  }
  if (status === "mixed_blind_post_hoc") {
    return `<span class="valst-badge valst-blind-mixed"${ttl}>${escapeHtml(t("valStBlindMixed"))}</span>`;
  }
  if (status === "not_blind_post_hoc") {
    return `<span class="valst-badge valst-blind-no"${ttl}>${escapeHtml(t("valStBlindNo"))}</span>`;
  }
  if (status === "unreadable") {
    return `<span class="valst-badge valst-pill-unreadable"${ttl}>${escapeHtml(t("valStUnreadable"))}</span>`;
  }
  return `<span class="valst-badge valst-blind-unknown"${ttl}>${escapeHtml(t("valStBlindUnknown"))}</span>`;
}

function valStatusMatchesFilter(entry, filter) {
  if (filter === "all") return true;
  if (entry.readable === false || entry.verdict === "UNREADABLE") return true;
  if (filter === "indep") {
    return entry.data_split === "independent_validation" || entry.data_split === "mixed_calib_and_holdout";
  }
  if (filter === "calib") {
    return entry.data_split === "calibration_data" || entry.data_split === "mixed_calib_and_holdout";
  }
  if (filter === "code") {
    return entry.data_split === "code_or_analytic";
  }
  return true;
}

function valStatusRenderDois(entry) {
  const dois = Array.isArray(entry.dois) ? entry.dois : [];
  const links = dois
    .filter((d) => typeof d === "string" && d.startsWith("10."))
    .map((d) => {
      const href = `https://doi.org/${encodeURI(d)}`;
      return `<a class="valst-doi-link" href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">${escapeHtml(d)}</a>`;
    });
  const top = links.length ? links.join("<br/>") : `<span class="muted">${escapeHtml(t("valStNoDoi"))}</span>`;
  const sub = entry.source_ref ? `<span class="valst-sub">${escapeHtml(entry.source_ref)}</span>` : "";
  return `${top}${sub}`;
}

function renderValidationStatusFromData(data) {
  lastValidationStatus = data;
  renderValidationStatus();
}

function renderValidationStatus() {
  const sumEl = $("valStatusSummary");
  const bannerEl = $("valStatusFileBanner");
  const bodyEl = $("valStatusBody");
  if (!bodyEl) return;

  const data = lastValidationStatus;
  if (!data || !Array.isArray(data.entries)) {
    if (sumEl) {
      sumEl.innerHTML = `<span class="valst-pill valst-pill-unreadable">${escapeHtml(t("valStSumUnreadable"))}: 1</span>`;
    }
    if (bannerEl) {
      bannerEl.classList.remove("hidden");
      bannerEl.textContent = `${t("valStLoadErr")} (${t("valStUnreadable")}).`;
    }
    bodyEl.innerHTML = `<tr class="valst-row-unreadable"><td colspan="7">${escapeHtml(t("valStLoadErr"))} (${escapeHtml(t("valStUnreadable"))})</td></tr>`;
    return;
  }

  // Recompute exact integer counts from entries (never compute a pass percentage!)
  const sorted = [...data.entries].sort((a, b) => {
    const ra = valStatusVerdictRank(a.readable === false ? "UNREADABLE" : a.verdict);
    const rb = valStatusVerdictRank(b.readable === false ? "UNREADABLE" : b.verdict);
    if (ra !== rb) return ra - rb;
    return String(a.id || "").localeCompare(String(b.id || ""));
  });

  let nFail = 0;
  let nNotEval = 0;
  let nUnreadable = 0;
  let nPass = 0;
  let nIndep = 0;
  let nCalib = 0;
  let nMixed = 0;
  let nCode = 0;
  for (const e of sorted) {
    const v = e.readable === false ? "UNREADABLE" : e.verdict;
    if (v === "FAIL") nFail += 1;
    else if (v === "NOT_EVALUATED") nNotEval += 1;
    else if (v === "PASS") nPass += 1;
    else nUnreadable += 1;

    if (e.data_split === "independent_validation") nIndep += 1;
    else if (e.data_split === "calibration_data") nCalib += 1;
    else if (e.data_split === "mixed_calib_and_holdout") nMixed += 1;
    else if (e.data_split === "code_or_analytic") nCode += 1;
  }

  if (sumEl) {
    const parts = [
      `<span class="valst-pill valst-pill-fail">${escapeHtml(t("valStSumFail"))}: ${nFail}</span>`,
      `<span class="valst-pill valst-pill-noteval">${escapeHtml(t("valStSumNotEval"))}: ${nNotEval}</span>`,
      `<span class="valst-pill valst-pill-unreadable">${escapeHtml(t("valStSumUnreadable"))}: ${nUnreadable}</span>`,
      `<span class="valst-pill valst-pill-pass">${escapeHtml(t("valStSumPass"))}: ${nPass}</span>`,
      `<span class="valst-pill valst-pill-meta">${escapeHtml(t("valStSumIndep"))}: ${nIndep} · ${escapeHtml(t("valStSumCalib"))}: ${nCalib} · ${escapeHtml(t("valStSumMixed"))}: ${nMixed} · ${escapeHtml(t("valStSumCode"))}: ${nCode}</span>`,
      `<span class="valst-pill valst-pill-meta">${escapeHtml(t("valStSumTotal"))}: ${sorted.length}</span>`,
    ];
    sumEl.innerHTML = parts.join("");
  }

  const badFiles = Array.isArray(data.source_files)
    ? data.source_files.filter((f) => f && f.readable === false)
    : [];
  const unreadableCount = Math.max(nUnreadable, badFiles.length);
  if (bannerEl) {
    if (unreadableCount > 0) {
      const detail = badFiles.length
        ? " " + badFiles.map((f) => `${f.path} (${f.error || t("valStUnreadable")})`).join("; ")
        : "";
      bannerEl.classList.remove("hidden");
      bannerEl.textContent = tf("valStUnreadableWarn", { n: unreadableCount }) + detail;
    } else {
      bannerEl.classList.add("hidden");
      bannerEl.textContent = "";
    }
  }

  const visible = sorted.filter((e) => valStatusMatchesFilter(e, valStatusSplitFilter));
  if (!visible.length) {
    bodyEl.innerHTML = `<tr><td colspan="7" class="muted">${escapeHtml(t("valStEmptyFilter"))}</td></tr>`;
    return;
  }

  bodyEl.innerHTML = visible
    .map((e) => {
      const isBad = e.readable === false || e.verdict === "UNREADABLE";
      const effVerdict = isBad ? "UNREADABLE" : e.verdict;
      const rowCls = effVerdict === "FAIL"
        ? "valst-row-fail"
        : effVerdict === "NOT_EVALUATED"
          ? "valst-row-noteval"
          : effVerdict === "UNREADABLE"
            ? "valst-row-unreadable"
            : "";
      const resultText = isBad
        ? (e.error ? `${t("valStUnreadable")}: ${e.error}` : t("valStUnreadable"))
        : (e.result || "—");
      const critText = isBad ? t("valStUnreadable") : (e.criterion || "—");
      return `<tr class="${rowCls}" data-verdict="${escapeHtml(effVerdict)}" data-split="${escapeHtml(e.data_split || "unreadable")}" data-id="${escapeHtml(e.id || "")}">
        <td><strong>${escapeHtml(e.name || e.id || "")}</strong><span class="valst-sub"><code>${escapeHtml(e.id || "")}</code> · ${escapeHtml(e.source_file || "")}</span></td>
        <td>${valStatusVerdictBadge(effVerdict, !isBad)}</td>
        <td>${valStatusSplitBadge(isBad ? "unreadable" : e.data_split)}</td>
        <td>${valStatusBlindBadge(isBad ? "unreadable" : e.blind_status, e.blind_note)}</td>
        <td>${valStatusRenderDois(e)}</td>
        <td>${escapeHtml(critText)}</td>
        <td>${escapeHtml(resultText)}</td>
      </tr>`;
    })
    .join("");
}

async function loadValidationStatus() {
  try {
    const res = await fetch("/api/validation-status");
    const data = await res.json();
    if (!res.ok) throw new Error(data?.error || `HTTP ${res.status}`);
    lastValidationStatus = data;
    renderValidationStatus();
  } catch (err) {
    lastValidationStatus = {
      schema: "detforge.validation_status/v1",
      read_only: true,
      source_files: [{ path: "/api/validation-status", readable: false, error: err?.message || "fetch error" }],
      entries: [{
        id: "validation_status_endpoint",
        name: "GET /api/validation-status",
        verdict: "UNREADABLE",
        readable: false,
        dois: [],
        source_ref: "/api/validation-status",
        criterion: "",
        result: `${t("valStUnreadable")}: ${err?.message || "fetch error"}`,
        blind_status: "unreadable",
        blind_note: "",
        data_split: "unreadable",
        source_file: "/api/validation-status",
        error: err?.message || "fetch error",
      }],
    };
    renderValidationStatus();
  }
}

function setValStatusSplitFilter(filter) {
  valStatusSplitFilter = filter;
  const map = {
    all: "btnValSplitAll",
    indep: "btnValSplitIndep",
    calib: "btnValSplitCalib",
    code: "btnValSplitCode",
  };
  for (const [k, btnId] of Object.entries(map)) {
    $(btnId)?.classList.toggle("active", k === filter);
  }
  if (lastValidationStatus) renderValidationStatus();
}

function setupValidationStatusInteractions() {
  $("btnValStatusRefresh")?.addEventListener("click", () => loadValidationStatus());
  $("btnValSplitAll")?.addEventListener("click", () => setValStatusSplitFilter("all"));
  $("btnValSplitIndep")?.addEventListener("click", () => setValStatusSplitFilter("indep"));
  $("btnValSplitCalib")?.addEventListener("click", () => setValStatusSplitFilter("calib"));
  $("btnValSplitCode")?.addEventListener("click", () => setValStatusSplitFilter("code"));
}

// Test hooks for the Playwright smoke (pure helpers; no side effects).
window.__dfUi = Object.assign(window.__dfUi || {}, {
  strictFiniteNumber,
  parseSweepValueList,
  evalSimpleParam,
  collectInvalidGeometryDims,
  getInvalidGeometryParamMsg,
  refreshGeometryParamWarning,
  parseSensorBiasV,
  formatBiasV,
  getSensorBiasMismatchMsg,
  refreshSensorBiasWarnings,
  opticsHistBinGeometry,
  spectroPlacePeakLabelY,
  renderValidationStatusFromData,
  loadValidationStatus,
  getLastValidationStatus: () => lastValidationStatus,
  ucmpComputeActiveSetup,
  ucmpProjectBiasV,
  ucmpProjectTempC,
  ucmpNearestIndex,
  ucmpBinEdges,
  ucmpFx,
  uqRowsFromActiveRun,
  renderUqBudgetParamRows,
  readUqBudgetRowsFromTable,
  buildUqBudgetPayload,
  validateUqInputs,
  uqFx,
  runUqBudgetUi,
  uqBudgetSyncThenRun,
  getLastUqBudget: () => lastUqBudget,
  getLastUserCompare: () => lastUserCompare,
  getLastRun: () => lastRun,
  applyTheme,
  getTheme: () => currentTheme,
  startTour,
  closeTour,
  openTabSearch,
  closeTabSearch,
  setActiveCategory,
  getActiveCategory: () => activeCategory,
  getRecentTabs: () => [...recentTabs],
  BASIC_TABS,
  TOUR_STEPS,
  testRenderNullSafety: () => {
    const prevUq = lastUqBudget;
    const prevUc = lastUserCompare;
    const prevRes = lastBudget;
    try {
      lastUqBudget = {
        observable: "energy_fwhm", observable_label_tr: "enerji FWHM", observable_label_en: "energy FWHM",
        unit: "%", nominal: null, mean: null, total_sigma: null, relative_total_pct: null,
        ci68: [null, null], ci95: [null, null],
        statistical: { sigma: null, share_of_total_pct: null },
        parameter_sigma: null, parameter_share_of_total_pct: null,
        dominant_contributor: "none", assumption_count: 0, unspecified_source_count: 0,
        parameters: [{ rank: 1, name: "sensor_gain", source: "user", sobol_first: null, sobol_total: null, sigma: null, share_of_total_pct: null }],
      };
      renderUqBudgetResults();
      drawUqBudgetBarChart();
      lastUserCompare = {
        gate: { open: true, reasons: [] }, synthetic: false, dataset_sha256: "0".repeat(64),
        comparison: {
          x_unit: "keV", chi2: null, chi2_ndf: null, ndf: 0, ks_d: null, ks_p: null,
          scale: null, norm: null, normalization: "area", used_bins: 0, n_free_params: 0,
          d_position: null, d_position_pct: null, d_fwhm: null, d_resolution_pp: null,
          measured_peak: { position: null, fwhm: null, resolution_pct: null },
          simulated_peak: { position: null, fwhm: null, resolution_pct: null },
          x: [], measured: [], simulated: [], pull: [],
        },
      };
      renderUserCompareResults();
      drawUserComparePlots();
      lastBudget = {
        estimated_n_pe: null, share_stat_pct: null, share_enf_pct: null, share_elec_pct: null,
        share_intrinsic_pct: null, r_stat_pct: null, r_enf_pct: null, r_elec_pct: null,
        r_intrinsic_pct: null, dominant_source: "", recommendation: "",
        uncertainty_budget: lastUqBudget,
      };
      renderResolutionBudget();
      return {
        uqMetrics: $("uqBudgetMetrics")?.textContent || "",
        ucmpMetrics: $("ucmpMetrics")?.textContent || "",
        mcaUqHeadline: $("mcaUqHeadline")?.textContent || "",
      };
    } finally {
      lastUqBudget = prevUq;
      lastUserCompare = prevUc;
      lastBudget = prevRes;
      renderUqBudgetResults();
      drawUqBudgetBarChart();
      if (lastUserCompare) renderUserCompareResults();
      drawUserComparePlots();
      renderResolutionBudget();
    }
  },
});
