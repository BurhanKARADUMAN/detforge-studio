# PCB tasarım motoru: tasarım kuralı denetimi — DRC (`df-pcb::drc`)

`df-pcb::drc` modülü, kart tanımı (`Board`), bileşen yerleşimi (`Placement`) ve
yönlendirilmiş bakır geometrisini (`RoutedBoard`) yönlendiricinin iç ızgarasından tamamen
bağımsız sürekli 2B geometri ve ayrık küme (Union-Find) elektriksel süreklilik grafıyla denetler.

Tüm uzunluk, koordinat, iz genişliği ve boşluk değerleri `mm` birimindedir. Hiçbir açık işlev
hatalı, sonlu olmayan (`NaN`/`Inf`), boş veya geçersiz katmanlı girdilerde paniklemez; bozuk
geometriler yapılandırılmış `InvalidGeometry` (`DRC-GEOM`) bulgusu olarak raporlanır ve JSON
çıktısı daima geçerli sonlu sayılarla üretilir.

---

## 1. Denetlenen DRC kategorileri ve kural kodları

| Kategori (`DrcCategory`) | Kural kodu | Hata türü (`DrcViolationKind`) | Önem | Açıklama |
|---|---|---|---|---|
| **Kısa devre** (`short-circuit`) | `DRC-SHORT` | `ShortCircuit` | Hata | Farklı net'lere ait iz–iz, iz–via, via–via, iz–pad, via–pad veya pad–pad bakır kenar boşluğu `<= 0 mm`. |
| **Açık devre** (`open-circuit`) | `DRC-OPEN` | `OpenCircuit` | Hata | Çok pinli bir net'te kısmi bakır/iz var ancak tüm pinler tek bağlı bileşende değil (`>= 2` elektriksel ada); en kısa kopukluk koordinatı ve mesafesi raporlanır. |
| **Bağlanmamış net** (`unconnected-net`) | `DRC-UNCONN` | `UnconnectedNet` | Hata | `>= 2` pinli bir net için hiç iz/via yönlendirilmemiş; en kısa hava hattı (airwire) koordinatları raporlanır. |
| **Boşluk** (`clearance`) | `DRC-CLR-TT` / `TV` / `VV` / `TP` / `VP` / `PP` | `TraceToTraceClearance` vb. | Hata | Farklı net bakır çifti arasındaki pozitif kenar boşluğu `max(clr_a, clr_b)` kuralından küçük. |
| **Boşluk** (`clearance`) | `DRC-EDGE` | `EdgeClearance` | Hata | İz, via veya pad'in kart dış çerçevesine (içbükey çokgen köşeleri dahil) olan boşluğu `< edge_clearance_mm`. |
| **Boşluk** (`clearance`) | `DRC-CUTOUT` | `CutoutClearance` | Hata | İz, via veya pad'in kesik/montaj deliğine (`max(edge_clearance, min_hole_to_copper)`) olan boşluğu yetersiz. |
| **Boşluk** (`clearance`) | `DRC-IPC2221` | `VoltageClearance` | Hata | `max_voltage_v` tanımlı net sınıfının boşluk kuralı veya yüksek gerilim bakır aralığı IPC-2221B Tablo 6-1 sınırının altında. |
| **İz genişliği** (`trace-width`) | `DRC-WIDTH-MIN` / `DRC-WIDTH-MAX` | `TraceWidthMin` / `TraceWidthMax` | Hata | İz genişliği küresel/net sınıfı alt sınırından dar veya isteğe bağlı `max_trace_width_mm` üst sınırından geniş. |
| **Üretim / via** (`manufacturing`) | `DRC-VIA-DRILL` / `DIAM` / `RING` / `AR` / `SPAN` | `ViaDrill`, `ViaDiameter`, `ViaAnnularRing`, `ViaAspectRatio`, `ViaLayerSpan` | Hata | Via delik çapı, pad dış çapı, halka genişliği `(pad - delik)/2`, en-boy oranı (`kalınlık/delik`) veya kör/gömülü katman aralığı ihlali. |
| **Üretim / via** (`manufacturing`) | `DRC-VIP` | `ViaInPad` | Hata | `allow_via_in_pad = false` iken aynı net pad'i üzerine yerleştirilen via. |
| **Üretim / via** (`manufacturing`) | `DRC-GEOM` | `InvalidGeometry` | Hata | Sonlu olmayan (`NaN`/`Inf`) koordinat, `<= 0` genişlik/çap veya geçersiz bakır katman indeksi. |
| **Yerleşim** (`placement`) | `DRC-PLACE` | `PlacementViolation` | Hata | Bileşen gövde çakışması, kart dışı taşma veya kesik çakışması (`check_placement = true`). |
| **Bakır temizliği** (`copper-hygiene`) | `DRC-FLOAT` | `FloatingCopper` | Uyarı | Yerleşimde tanımlı olmayan net'e ait iz/via veya hiçbir pine bağlı olmayan yüzen bakır adası (`check_floating_copper = true`). |

---

## 2. Yapılandırma (`DrcConfig`) ve `.dfdrc.json` rapor biçimi

| Alan | Varsayılan | Açıklama ve doğrulama sınırı |
|---|---|---|
| `check_placement` | `true` | Bileşen gövde/kenar/kesik yerleşim denetimini DRC raporuna dahil eder. |
| `component_clearance_mm` | `0.50` | Aynı yüz bileşen gövde boşluğu (`>= 0 mm`). |
| `check_voltage_clearance` | `true` | IPC-2221B Tablo 6-1 gerilim boşluğu denetimi. |
| `voltage_environment` | `"external-coated"` | `internal` (B1), `external-coated` (B4, lehim maskeli) veya `external-uncoated` (B2). |
| `check_floating_copper` | `true` | Sahipsiz veya pine bağlı olmayan bakır adalarını `Uyarı` olarak raporlar. |
| `connection_tol_mm` | `0.0001` | Elektriksel süreklilik için merkez çizgisi / pin temas toleransı `[0, 1]` mm. |
| `exclude_ground` | `false` | `true` ise toprak ağları açık/bağlanmamış net kontrolünden hariç tutulur (kısa devre ve boşluk yine denetlenir). |
| `exclude_nets` | `[]` | Açık/bağlanmamış net kontrolünden hariç tutulacak ek net adları (büyük/küçük harf duyarsız). |

Rapor çıktıları:
- **Yapılandırılmış JSON (`.dfdrc.json`)**: şema sürümü `detforge.studio.pcb-drc/v1`
  (`DrcReport::to_file_json_pretty` / `DrcReport::from_file_json`, `deny_unknown_fields`).
- **Türkçe ve İngilizce Markdown raporları**: `DrcReport::to_markdown_tr()` ve
  `DrcReport::to_markdown_en()` — kategori özeti, gözlenen en küçük fiziksel paylar, net
  süreklilik tablosu, koordinatlı bulgu listesi, her bulgu için somut çözüm önerisi ve
  genel `GEÇTİ (TEMİZ)` / `GEÇTİ (UYARILI)` / `KALDI (HATA VAR)` onay bloğu içerir.
- **Bit düzeyinde determinizm**: `traces`, `vias`, `components` ve `nets` dilimlerinin sırası
  değiştirilse bile `run_drc` özdeş `DrcReport` üretir.

---

## 3. Kasıtlı hatalı kart testi (`deliberate_faulty_board_fixture`)

`df_pcb::deliberate_faulty_board_fixture()` ve karşılık gelen bağımsız örnek dosyaları:
- Kart: `examples/pcb/drc_faulty_board.dfpcb.json` (32 × 22 mm, 2 katmanlı 1.60 mm FR-4, `MH1` Ø 2.4 mm montaj deliği)
- Yerleşim: `examples/pcb/drc_faulty_placement.dfplace.json` (22 bileşen, 12 net; yerleşim kendi içinde temizdir)
- Yönlendirme: `examples/pcb/drc_faulty_routing.dfroute.json` (19 iz, 2 via; 16 yalıtılmış kasıtlı hata)

Aşağıdaki tablo kasıtlı olarak yerleştirilen 16 hatayı, beklenen analitik ölçümleri ve DRC raporunun
sunduğu çözüm önerilerini özetler:

| ID | Kural kodu | Hata türü | Net / Katman | Konum (mm) | Ölçülen / Gerekli | Önerilen çözüm |
|---|---|---|---|---|---|---|
| F01 | `DRC-WIDTH-MIN` | Minimum iz genişliği | `NET_WIDTH` / `F.Cu` | `(5.000, 4.000)` | `0.0800 / 0.1500 mm` | İz genişliğini en az `0.1500 mm` yapın. |
| F02 | `DRC-WIDTH-MAX` | Maksimum iz genişliği | `NET_WIDTH` / `F.Cu` | `(9.000, 4.000)` | `1.2500 / 1.0000 mm` | İz genişliğini en fazla `1.0000 mm` değerine düşürün veya üst sınırı güncelleyin. |
| F03 | `DRC-CLR-TT` | İz–iz boşluğu | `NET_CLR_A ↔ NET_CLR_B` / `F.Cu` | `y ≈ 7.655` | `0.0600 / 0.1500 mm` | İki iz arasındaki boşluğu en az `0.0900 mm` artırın veya birini `B.Cu` katmanına taşıyın. |
| F04 | `DRC-SHORT` | Kısa devre | `NET_SHORT_A ↔ NET_SHORT_B` / `F.Cu` | `(7.000, 14.000)` | `-0.2500 / 0.1500 mm` | Kesişen izlerden birini via ile `B.Cu` katmanına alarak kısa devreyi giderin. |
| F05 | `DRC-OPEN` | Açık devre | `NET_OPEN` / tüm kart | `(18.000, 4.000) ↔ (19.500, 4.000)` | `2 / 1 ada` (`1.500 mm` kopukluk) | `1.500 mm` boşluğu `>= 0.25 mm` izle kapatın. |
| F06 | `DRC-UNCONN` | Bağlanmamış net | `NET_UNCONN` / tüm kart | `(14.000, 7.500) ↔ (22.000, 7.500)` | `0 / 1 bağlantı` (`8.000 mm` hava hattı) | `TP_U1.1 ↔ TP_U2.1` arasında `>= 0.25 mm` iz yönlendirin. |
| F07 | `DRC-VIA-DRILL` | Via delik çapı | `NET_BAD_VIA` / `F.Cu` | `(18.000, 12.000)` | `0.1500 / 0.3000 mm` | Delik çapını en az `0.3000 mm` yapın. |
| F08 | `DRC-VIA-DIAM` | Via pad çapı | `NET_BAD_VIA` / `F.Cu` | `(18.000, 12.000)` | `0.3500 / 0.6000 mm` | Via pad dış çapını en az `0.6000 mm` yapın. |
| F09 | `DRC-VIA-RING` | Via halka genişliği | `NET_BAD_VIA` / `F.Cu` | `(18.000, 12.000)` | `0.1000 / 0.1250 mm` | `(pad - delik)/2 >= 0.1250 mm` olacak şekilde pad çapını artırın. |
| F10 | `DRC-VIA-AR` | Via en-boy oranı | `NET_BAD_VIA` / `F.Cu` | `(18.000, 12.000)` | `0.1500 / 0.2000 mm` (`10.67:1 > 8.0:1`) | En-boy oranı `<= 8.0:1` için delik çapını `>= 0.2000 mm` (kural: `>= 0.3000 mm`) yapın. |
| F11 | `DRC-VIP` | Pad içi via | `NET_BAD_VIA` / `F.Cu` | `(14.000, 12.000)` | `-0.5500 / 0.0000 mm` | Via'yı kısa bir çıkış iziyle `TP_V1.1` pad'inin dışına taşıyın veya `allow_via_in_pad` açın. |
| F12 | `DRC-CUTOUT` | Montaj deliği boşluğu | `NET_HOLE` / `F.Cu` | `(16.000, 16.600)` | `0.0750 / 0.3000 mm` (`MH1`) | İzi `MH1` deliğinden en az `0.2250 mm` daha uzağa yönlendirin. |
| F13 | `DRC-EDGE` | Kart kenarı boşluğu | `NET_EDGE` / `F.Cu` | `y = 21.750` | `0.1250 / 0.3000 mm` | İzi üst kenardan içeri doğru en az `0.1750 mm` çekin. |
| F14 | `DRC-CLR-PP` | Pad–pad boşluğu | `HV_LINE ↔ NET_PAD_ADJ` / `F.Cu` | `(27.500, 14.000)` | `0.0500 / 0.2000 mm` | `J_CLOSE` pin aralığını artırın veya daha küçük pad / uygun ayak izi kullanın. |
| F15 | `DRC-IPC2221` | IPC-2221B gerilim boşluğu | `hv_bias` (250 V, B4) | kural tablosu | `0.2000 / 0.4000 mm` | `hv_bias` sınıfının `clearance_mm` değerini en az `0.4000 mm` yapın. |
| F16 | `DRC-FLOAT` | Yüzen / sahipsiz bakır (Uyarı) | `ORPHAN_NET` / `B.Cu` | `(27.000, 3.000)` | `4.0000 mm` | Tanımsız `ORPHAN_NET` izini silin veya geçerli bir net'e atayın. |

Bütünleşik test paketi (`crates/df-pcb/tests/drc.rs`):
- Temiz 2 katmanlı yönlendirme kıyaslamaları (`small_2layer_crossing_benchmark` A* ve Lee,
  `sipm_tia_carrier_board`) → 0 hata, 0 uyarı (`GEÇTİ (TEMİZ)`).
- Kasıtlı hatalı kart (`deliberate_faulty_board_fixture` + `examples/pcb/drc_faulty_*.json`) →
  16/16 kasıtlı hatanın tamamı yakalanır ve her biri için Türkçe + İngilizce çözüm önerisi üretilir.
- Yalıtılmış bakır çifti testleri (iz–via, via–via, 4 katmanlı çakışmayan kör via'lar, iz–pad,
  via–pad, karşı yüz pad'leri), içbükey L-çokgen/yarık/çokgen kesikler, yerleşim çakışması,
  determinizm, JSON gidiş-dönüş ve paniksiz bozuk girdi testleri.

---

## 4. Bilinen sınırlar

- **Dairesel pad modeli**: tam ayak izi (dikdörtgen/oval/özel SMD pad) geometrisi henüz
  `Placement` şemasına bağlanmadığından pad'ler `routed.pad_radius_mm` yarıçaplı dairesel bakır
  olarak denetlenir.
- **Serigrafi (silkscreen) ve lehim maskesi köprüsü (solder mask sliver)**: `silkscreen_clearance_mm`
  şemada saklanır ve (`pcb-gerber.md`) serigrafi katmanını dışa aktarır, ancak serigrafi metin/çizgi geometrisi ve lehim maskesi açıklığı DRC motorunda geometrik olarak denetlenmez.
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
- **Bakır dolgu (copper pour / zone) ve asit tuzağı (acid trap)**: Dolu çokgen bölgeler, termal
  köprüler ve dar açı (< 90°) aşındırma tuzakları kapsamı dışındadır.
- **Karesel çift tarama karmaşıklığı**: Bakır çifti boşluk taraması `O(N²)` sürekli kesin mesafe
  hesabı kullanır; tipik detektör ön-uç kartlarında (`< 2 000` iz/via) milisaniyeler sürer, çok
  büyük (> 20 000 parça) kartlarda ileride uzaysal indeks (R-tree / ızgara bölme) eklenebilir.
- **Yüksek rakım / kirlilik düzeltmesi**: IPC-2221B gerilim boşluğu deniz seviyesi–3050 m (B1/B2/B4)
  tablosunu uygular; vakum, yüksek rakım veya IEC 60664-1 kirlilik derecesi düzeltmesi içermez.
