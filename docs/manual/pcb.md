# PCB tasarım motoru: şematikten üretime (`df-pcb`)

`df-pcb` motoru, radyasyon dedektörü ön-uç kartlarını (SiPM/PMT + TIA) uçtan uca tasarlamak için 8 modüllü deterministik ve paniksiz bir baskı devre tasarım hattı sunar:

1. ** Şematik & SPICE netlist (`df-pcb::model`, `netlist`)**: bileşen, pin, net ve alt devre veri modeli; `parse_netlist(write_netlist(s)) == s` kayıpsız gidiş-dönüş (`R, C, L, V, I, D, E, G, Q, M, X`).
2. ** Footprint kütüphanesi & KiCad (`df-pcb::footprint`)**: yerleşik `0402`, `0603`, `0805`, `SOT-23-3`, `SOIC-8`, `SiPM 3 mm` tekil ve `N×M` pad dizisi (`sipm_array_footprint`); KiCad 5 `(module...)` ve KiCad 6/7/8 `(footprint...)` `.kicad_mod` S-ifade içe/dışa aktarıcısı (`detforge.studio.pcb-footprint/v1`).
3. ** Kart tanımı (`df-pcb::board`, `df-schema::pcb`)**: katman yığını (`stackup`), dış çerçeve/kesikler (`outline`, `cutouts`) ve IPC-2221B tasarım kuralları (`design_rules`).
4. ** Yerleşim & Rat's Nest (`df-pcb::placement`)**: elle yerleşim (konum, döndürme, üst/alt yüz, kilitleme, ızgara yaslama), deterministik tohumlu kuvvet tabanlı otomatik yerleşim (`MAX_PLACEMENT_ITERATIONS = 50 000`) ve kesin Öklidyen MST (Prim) rat's nest / HPWL / hava hattı kesişim sayımı (`detforge.studio.pcb-placement/v1`).
5. ** Yönlendirme (`df-pcb::router`)**: ızgara tabanlı 2+ katmanlı Lee / A* yönlendirici ve via geçişleri — ayrıntılar: [`pcb-yonlendirme.md`](pcb-yonlendirme.md).
6. ** Tasarım Kuralı Denetimi — DRC (`df-pcb::drc`)**: sürekli 2B geometri + Union-Find elektriksel süreklilik denetimi (`DRC-SHORT`, `DRC-OPEN`, `DRC-UNCONN`, `DRC-CLR-*`, `DRC-IPC2221`) — ayrıntılar: [`pcb-drc.md`](pcb-drc.md).
7. ** Parazitik çıkarım & SPICE geri besleme (`df-pcb::parasitics`)**: Hammerstad–Jensen mikroşerit ve Cohn–Wadell stripline `R_dc/R_ac/L/C/Z₀/t_pd`, IPC-2152 akım kapasitesi, via ve komşu iz kuplajı (`C_m/L_m`), SPICE `π`/`T`/çok-kesitli `π` (`MAX_PI_SECTIONS = 8`) geri beslemesi ve yerleşik L-kararlı TR-BDF2 MNA çözücüsüyle TIA darbe şekli etkisi (`detforge.studio.pcb-parasitics/v1`).
8. ** Üretim çıktıları (`df-pcb::gerber`)**: metrik Gerber RS-274X, Excellon NC delik ve bağımsız SVG kart/şematik önizlemeleri — ayrıntılar: [`pcb-gerber.md`](pcb-gerber.md).

Tüm uzunluklar `mm`, alanlar `mm²`, iletkenlik `S/m`, gerilimler `V`, direnç `Ω`, endüktans `nH`, kapasitans `pF` birimindedir. Katman yığını **yukarıdan aşağıya** sıralıdır (`layers[0]` en üst dış katmandır; `z` koordinatı ise alt yüzeyden yukarı doğru `0 .. total_thickness_mm` aralığında hesaplanır).

---

## 1. Şema (`pcb` bloğu ve `.dfpcb.json`)

Kart tanımı iki biçimde kullanılabilir:
1. Bir `.dfproj.json` projesinin isteğe bağlı `"pcb"` bloğu olarak (bkz. `examples/pcb_tia_board.dfproj.json`).
   `ProjectFile::validate_issues()` ve `/api/validate` tüm `pcb.*` alanlarını noktalı yol ile doğrular.
2. Bağımsız sürüm etiketli `.dfpcb.json` kart dosyası olarak (`schema_version: "detforge.studio.pcb-board/v1"`,
   bkz. `examples/pcb/tia_2layer_board.dfpcb.json`).

Tüm şema yapıları `deny_unknown_fields` ile korunur; bilinmeyen alanlar sessizce yutulmaz.

```json
"pcb": {
  "name": "LYSO SiPM + Fast TIA 2-Layer Carrier",
  "stackup": {
    "layers": [
      { "name": "F.Mask", "kind": "solder-mask", "thickness_mm": 0.015, "material": "LPI Solder Mask", "epsilon_r": 3.5, "loss_tangent": 0.025 },
      { "name": "F.Cu",   "kind": "copper",      "thickness_mm": 0.035, "material": "Cu 1oz", "conductivity_s_m": 58000000.0, "role": "signal" },
      { "name": "Core",   "kind": "dielectric",  "thickness_mm": 1.500, "material": "FR-4", "epsilon_r": 4.4, "loss_tangent": 0.02 },
      { "name": "B.Cu",   "kind": "copper",      "thickness_mm": 0.035, "material": "Cu 1oz", "conductivity_s_m": 58000000.0, "role": "plane" },
      { "name": "B.Mask", "kind": "solder-mask", "thickness_mm": 0.015, "material": "LPI Solder Mask", "epsilon_r": 3.5, "loss_tangent": 0.025 }
    ],
    "target_thickness_mm": 1.60
  },
  "outline": {
    "kind": "rectangle",
    "origin_mm": [0.0, 0.0],
    "width_mm": 35.0,
    "height_mm": 25.0,
    "corner_radius_mm": 2.0
  },
  "cutouts": [
    { "kind": "hole", "id": "MH1", "center_mm": [3.5, 3.5], "diameter_mm": 2.7, "plated": false }
  ],
  "design_rules": {
    "min_trace_width_mm": 0.15,
    "default_trace_width_mm": 0.25,
    "min_clearance_mm": 0.15,
    "min_hole_to_copper_mm": 0.25,
    "edge_clearance_mm": 0.30,
    "via": {
      "min_drill_mm": 0.30,
      "default_drill_mm": 0.30,
      "min_annular_ring_mm": 0.125,
      "min_diameter_mm": 0.60,
      "default_diameter_mm": 0.60,
      "max_aspect_ratio": 8.0,
      "allow_blind_buried": false
    },
    "net_classes": {
      "hv_bias": {
        "trace_width_mm": 0.25,
        "clearance_mm": 0.40,
        "via_drill_mm": 0.30,
        "via_diameter_mm": 0.65,
        "max_voltage_v": 60.0,
        "nets": ["V_BIAS", "HV_SIPM"]
      }
    }
  }
}
```

---

## 2. Katman yığını (`stackup`) ve fiziksel analiz

| Alan / Tür | Açıklama ve doğrulama sınırı |
|---|---|
| `layers[].name` | Boş olamaz; büyük/küçük harften bağımsız benzersiz olmalıdır (`pcb.stackup.layers[i].name`). |
| `layers[].kind` | `copper`, `dielectric`, `solder-mask`, `silkscreen`. |
| `layers[].thickness_mm` | Sonlu, `(0, 20]` mm aralığında. |
| `layers[].epsilon_r` | `dielectric` için zorunlu (`[1, 100]`); `copper` üzerinde yasak. |
| `layers[].loss_tangent` | İsteğe bağlı `[0, 1)`; `copper` üzerinde yasak. |
| `layers[].conductivity_s_m` | Yalnız `copper` üzerinde (`> 0`, varsayılan tavlanmış bakır `5.8e7 S/m`). |
| `layers[].role` | Yalnız `copper` üzerinde: `signal`, `plane`, `mixed`. |
| `target_thickness_mm` | İsteğe bağlı nominal kart kalınlığı `(0, 50]` mm; toplam katman kalınlığı IPC-A-600 Sınıf 2 toleransı `±max(%10, 0.10 mm)` içinde olmalıdır. |
| `surface_finish` | Pad yüzey kaplaması (varsayılan `"ENIG"`). |

Yapısal katman kuralları:
- En az bir `copper` katmanı bulunmalıdır.
- Ardışık herhangi iki `copper` katmanı arasında en az bir `dielectric` katmanı bulunmalıdır.
- `solder-mask` ve `silkscreen` katmanları dış bakır katmanların arasına yerleştirilemez.

`df-pcb::board` yardımcı işlevleri:
- Hazır ön ayarlar: `standard_2layer_fr4_stackup()` (1.60 mm, simetrik), `standard_4layer_fr4_stackup()` (1.60 mm, simetrik), `sipm_tia_carrier_board()`.
- `stackup_layer_spans` / `copper_layer_spans`: her katman için alt yüzeyden ölçülen `[z_bottom_mm, z_top_mm]` aralığı.
- `dielectric_between_copper(stackup, cu_a, cu_b)`: iki bakır katman arasındaki toplam dielektrik kalınlığı `h` ve seri-kondansatör harmonik ortalaması `ε_eff = (Σ h_i) / Σ(h_i / ε_{r,i})`.
- `is_stackup_symmetric(stackup, tol_mm)`: eğilme/burkulma (bow/twist) önleme için orta düzleme göre simetri kontrolü.
- `copper_oz_to_mm` / `copper_mm_to_oz`: IPC-4562 nominal `1 oz = 0.035 mm` (`35 µm`) dönüşümü.

---

## 3. Kart çerçevesi (`outline`) ve kesikler (`cutouts`)

- `BoardOutline::Rectangle { origin_mm, width_mm, height_mm, corner_radius_mm }`:
  - `0 < width_mm, height_mm <= 2000 mm`, `0 <= corner_radius_mm <= min(width, height) / 2`.
  - `corner_radius_mm == width/2 == height/2` durumunda tam dairesel (ör. PMT tabanı) kartlar tam analitik alan/çevre ve işaretli uzaklık (SDF) ile desteklenir.
- `BoardOutline::Polygon { points_mm }`:
  - En az 3, en fazla 10 000 köşe; sıfır uzunluklu kenar, 180° katlanma, kendi kendini kesme ve sıfır alan reddedilir. İçbükey (ör. L biçimli) çokgenler desteklenir.
- `BoardCutout`:
  - `Hole` (`center_mm`, `diameter_mm`, `plated`), `Slot` (`origin_mm`, `width_mm`, `height_mm`) veya `Polygon` (`points_mm`).
  - Her kesik kart dış çerçevesinin **kesinlikle içinde** olmalı ve başka bir kesikle çakışmamalıdır.
- Geometrik sorgular: `bounds_mm()`, `outer_area_mm2()`, `net_area_mm2()`, `perimeter_mm()`, `contains_point(pt)`, `distance_to_edge_mm(pt)`, `is_inside_copper_keepout(pt)`, `outline_polygon_mm(arc_segments)` (her zaman CCW sıralı).

---

## 4. Tasarım kuralları (`design_rules`) ve IPC-2221B

| Kural | Varsayılan (`standard_design_rules`) | Açıklama ve sınır |
|---|---|---|
| `min_trace_width_mm` | `0.15 mm` (~6 mil) | Üretilebilir en küçük bakır iz genişliği (`> 0`). |
| `default_trace_width_mm` | `0.25 mm` (~10 mil) | Varsayılan yönlendirme iz genişliği (`>= min_trace_width_mm`). |
| `max_trace_width_mm` | `None` | İsteğe bağlı üst sınır (`>= default_trace_width_mm`). |
| `min_clearance_mm` | `0.15 mm` | Bakır–bakır en küçük boşluk (`> 0`). |
| `min_hole_to_copper_mm` | `0.25 mm` | Delik kenarı–bakır boşluğu (`> 0`). |
| `edge_clearance_mm` | `0.30 mm` | Bakır–kart kenarı/kesik boşluğu (`>= 0`, kart içinde kullanılabilir alan bırakmalı). |
| `via.min_drill_mm` / `default_drill_mm` | `0.30 mm` / `0.30 mm` | En küçük ve varsayılan delik çapı; `board_thickness / min_drill <= max_aspect_ratio`. |
| `via.min_annular_ring_mm` | `0.125 mm` (~5 mil) | `(diameter - drill) / 2 >= min_annular_ring_mm`. |
| `via.min_diameter_mm` / `default_diameter_mm` | `0.60 mm` / `0.60 mm` | Via pad dış çapı (en az `drill + 2 * min_annular_ring_mm`). |
| `via.max_aspect_ratio` | `8.0` | Delik kaplama en-boy oranı üst sınırı (`[1, 50]`). |
| `via.allow_blind_buried` | `false` | `true` ise katman yığınında en az 4 bakır katmanı zorunludur. |

Net sınıfları (`net_classes`):
- Belirli net'lere (büyük/küçük harf duyarsız) daha sıkı `trace_width_mm`, `clearance_mm`, `via_drill_mm`, `via_diameter_mm` ve çalışma gerilimi `max_voltage_v` atanabilir.
- Her sınıf değeri küresel üretim minimumlarından küçük olamaz; aynı net birden fazla sınıfa atanamaz.
- `Board::check_trace`, `Board::check_via`, `Board::check_copper_point` ve `Board::check_voltage_clearances(ConductorEnvironment)` yapılandırılmış `RuleViolation` listesi döner.
- `ipc2221_min_clearance_mm(voltage_v, env)` IPC-2221B Tablo 6-1'den iç katman (B1), lehim maskeli dış katman (B4) ve kaplamasız dış katman (B2) en küçük iletken boşluklarını hesaplar.

Hazır kural setleri: `standard_design_rules()`, `fine_pitch_design_rules()`, `high_voltage_detector_rules()`.

---

## 5. Çalışan örnekler, doğrulama ve benchmark durumu

- **Uçtan uca çalışan örnekler:**
  - Şematikten yönlendirme, DRC, Gerber RS-274X, Excellon ve SVG'ye: `cargo run -p df-pcb --example tia_to_gerber`
  - 2 katmanlı vs 4 katmanlı SiPM+TIA parazitik çıkarım, SPICE geri besleme ve darbe şekli raporu: `cargo run -p df-pcb --example tia_parasitics`
- **Proje ve veri dosyaları:**
  - Örnek proje (`.dfproj.json`): `examples/pcb_tia_board.dfproj.json`
  - Bağımsız kart dosyası (`.dfpcb.json`): `examples/pcb/tia_2layer_board.dfpcb.json`
  - Bağımsız yerleşim dosyası (`.dfplace.json`): `examples/pcb/tia_2layer_placement.dfplace.json`
  - Kasıtlı 16-hata DRC kıyaslama seti: `examples/pcb/drc_faulty_*.json`
- **Alt modül kılavuzları:**
  - PCB Editörü, boş karttan Gerber'e: [`pcb-editor.md`](pcb-editor.md)
  - Yönlendirme (, Lee/A*, 2 katman, via): [`pcb-yonlendirme.md`](pcb-yonlendirme.md)
  - Tasarım kuralı denetimi — DRC: [`pcb-drc.md`](pcb-drc.md)
  - Gerber RS-274X, Excellon ve SVG: [`pcb-gerber.md`](pcb-gerber.md)
- **Benchmark ve doğrulama durumu:**
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
  - İç doğrulama `cargo test -p df-pcb` ve `cargo test -p df-schema` ile yapılır: kayıpsız SPICE netlist gidiş-dönüşü, KiCad `.kicad_mod` ayrıştırma/yazma, kuvvet tabanlı yerleşim/rat's nest, A*/Lee %100 yönlendirme (: 11 bağlantı), 16/16 kasıtlı DRC hatası tespiti, kapalı-form mikroşerit/stripline parazitik + TR-BDF2 TIA darbe şekli ve Gerber/Excellon/SVG biçim testleri.

## 6. Kart önizlemesi (PCB Editörü)

Editörün üst çubuğundaki **Önizleme** düğmesi (ya da tuvalde `Alt+3`) açık belgeyi gösterir; düzenleme ve geri alma hemen yansır. `Esc` editöre döndürür.

- **2B (`2`):** maske rengi, pad kaplaması, serigrafi ve delikler. Alt yüz, alttan bakıldığı gibi aynalanır. Sürükle: kaydır, tekerlek: yakınlaştır.
- **3B (`3`):** sürükle: döndür, sağ tuş ya da `Shift`: kaydır, tekerlek: yakınlaştır, `F`: diğer yüz, `Home`: kartın tamamı. WebGL yoksa yerine açık bir ileti çıkar, 2B görünüm çalışmaya devam eder.
- **Maske ve pad kaplaması** tarayıcıda saklanan görüntü seçimleridir; belgeyi ve Gerber dosyalarını değiştirmez. "Belgedeki" seçeneği belgede yazan kaplamayı kullanır.
- **Parça gövdeleri:** sağdaki liste her gövdenin kaynağını yazar. *İndirilen model*, yerel kütüphanede parçayla saklanan OBJ dosyasıdır. *Üretilmiş gövde*, tabanı F.Fab çiziminden (yoksa courtyard alanından) alınan bir bloktur; kılıflar yükseklik içermediği için yüksekliği yalnız temsilîdir. Üretilmiş gövdelerle kutu ya da mekanik boşluk denetimi yapmayın.

Sınırlar: belgede via örtme (tenting) bilgisi olmadığı için via halkaları maske altında çizilir; iç katmanlar gösterilmez; yalnız OBJ modeli okunur. EasyEDA modellerinin dönme ve yükseklik verisi iki yüzey montaj parçada gözle denetlendi; delikli parçalarda **ÖLÇÜLMEDİ**.

## 7. Bilinen sınırlar

- **Editör:** şema, yerleşim, elle yönlendirme, dolgu, DRC ve dışa aktarma [`pcb-editor.md`](pcb-editor.md) sayfasında anlatılır. Aşağıdaki ilk iki sınır editörün değil, `Board` + `Placement` + `RoutedBoard` üzerinde çalışan eski üretim yolunun (`df-pcb::drc`, `df-pcb::gerber`) sınırlarıdır; editör belgesi (`detforge.pcb/v2`) gerçek pad şekliyle denetlenir ve maske, pasta, dolgu katmanlarını yazar.
- **Dairesel pad yaklaşımı:** footprint kütüphanesi dikdörtgen/oval/yuvarlak-köşeli pad'leri destekler, ancak yönlendirme ve DRC katmanlarında pin pad'leri şimdilik `pad_radius_mm` yarıçaplı dairesel bakır olarak denetlenir.
- **Üretim çıktısı:** eski yol bakır dolgu, lehim maskesi (`F.Mask`/`B.Mask`) ve lehim pastası (`F.Paste`) üretmez. Dairesel yay (`G02`/`G03`) komutları iki yolda da yoktur; yaylar ve eğri kesikler kısa doğru parçalarıyla dışa aktarılır.
- **Çerçeve & IPC-2221B sınırları:** `BoardOutline::Polygon` yaylı kenar desteklemez (köşe yuvarlatma yalnız `Rectangle` biçimindedir). IPC-2221B boşluk tablosu deniz seviyesi–3050 m (B1/B2/B4) için geçerlidir; vakum/yüksek rakım veya IEC 60664-1 kirlilik derecesi düzeltmesi içermez.
- **Parazitik doğrulama sınırı:** Hammerstad–Jensen / Cohn–Wadell analitik kapalı formları ve 2B kuplaj tahminleri kullanılır; tam 3B elektromanyetik alan çözücüsü veya fiziksel VNA/TDR ölçümüyle karşılaştırma **ÖLÇÜLMEDİ**.
