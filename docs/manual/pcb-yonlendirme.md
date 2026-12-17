# PCB tasarım motoru: ızgara tabanlı Lee / A* yönlendirici (`df-pcb::router`)

`df-pcb::router` modülü, `Board` ve `Placement` tanımlarını girdi alarak
baskı devre kartındaki tüm etkin ağları (net) 2 katmanlı (veya çok katmanlı) bakır yığını
üzerinde katman geçişli via'larla otomatik yönlendirir ve bağımsız sürekli-geometri /
elektriksel süreklilik doğrulaması yapar.

Tüm uzunluk, koordinat, iz genişliği ve boşluk değerleri `mm` birimindedir. Hiçbir açık
işlev hatalı, sonlu olmayan (`NaN`/`Inf`), boş veya aşırı kısıtlı girdilerde paniklemez.

---

## 1. Algoritma ve mimari

Yönlendirici (`route_board(&board, &placement, &config)`) tek tip Kartezyen ızgara
(`grid_pitch_mm`, varsayılan `0.25 mm`) üzerinde tam sabit noktalı maliyetlerle (`0.1 µm`
çözünürlük, `u64`) çalışır; böylece platformdan bağımsız **bit düzeyinde deterministik**
sonuç üretir.

- **Algoritma seçimi (`RoutingAlgorithm`)**:
  - `a-star` (varsayılan): kabul edilebilir (admissible) Manhattan (4-komşu) veya
    oktilineer (8-komşu / 45°) + katman geçiş via alt sınırı sezgisiyle en kısa yol
    araması (`heuristic_weight = 1.0`).
  - `lee`: sıfır sezgili (`h = 0`) ağırlıklı dalga cephesi (Lee / Dijkstra) yayılımı.
    Tek ağlı en kısa yol problemlerinde A* ile özdeş en iyi maliyeti üretir.
- **2 katman ve tercihli yön (`LayerDirection`)**:
  - Varsayılan olarak çok katmanlı kartlarda `F.Cu` (katman 0) yatay (`Horizontal`),
    `B.Cu` (katman 1) dikey (`Vertical`) yön tercih eder; ters yön adımları
    `wrong_way_multiplier` (varsayılan `1.25`) katsayısıyla maliyetlendirilir.
  - Yön değişimleri `bend_cost_mm` (varsayılan `0.15 mm`), katman geçiş via'ları
    `via_cost_mm` (varsayılan `2.5 mm`) eşdeğer uzunluk cezası öder.
  - Via'lar `board.design_rules().via` ve ağ sınıfı (`net_classes`) kurallarına göre
    delik çapı (`drill_mm`), pad çapı (`diameter_mm`), halka genişliği, en-boy oranı ve
    `allow_via_in_pad` kuralını zorunlu kılar.
- **Izgara dışı pin bağlantısı ve çok pinli ağaç**:
  - Metrik olmayan ayak izleri (ör. `1.27 mm` SOIC-8 veya kuvvet tabanlı otomatik
    yerleşim konumları) en yakın yasal ızgara düğümlerine sürekli-geometri boşluk kontrolünden
    geçen kısa fanout uçlarıyla bağlanır.
  - 3+ pinli ağlarda Prim sırasıyla mevcut ağ bakır ağacına (Steiner benzeri çok hedefli
    arama) bağlanılır; doğrusal ızgara adımları tek `TraceSegment` olarak birleştirilir.
- **Sök-ve-yeniden-yönlendir (Rip-up and Reroute)**:
  - İlk geçişte bağlanamayan ağ kalırsa (`max_ripup_passes`, varsayılan `12`), yalnızca
    engelleri belirlemek için gevşetilmiş arama koşulur (kart kenarı, kesikler ve yabancı
    pad'ler yine sert engeldir), çakışan hücrelere tıkanıklık geçmişi cezası (`history_cost`)
    eklenir, engelleyen ağlar sökülüp önce başarısız ağ, sonra sökülen ağlar katı boşluk
    ızgarasında yeniden yönlendirilir.
  - Nihai çıktıya **yalnızca katı boşluk kurallarından geçen** iz ve via'lar yazılır;
    kısa devre veya boşluk ihlali içeren geçici yollar asla üretilmez.

---

## 2. Yapılandırma (`RouterConfig`) ve `.dfroute.json` biçimi

| Alan | Varsayılan | Açıklama ve doğrulama sınırı |
|---|---|---|
| `algorithm` | `"a-star"` | `"a-star"` veya `"lee"`. |
| `grid_pitch_mm` | `0.25` | Izgara adımı `(0, 50]` mm; toplam hücre `<= max_grid_cells`. |
| `via_cost_mm` | `2.5` | Katman geçiş via eşdeğer uzunluk cezası (`>= 0`). |
| `bend_cost_mm` | `0.15` | Köşe dönüş cezası (`>= 0`). |
| `wrong_way_multiplier` | `1.25` | Tercih dışı yön çarpanı (`>= 1.0`). |
| `allow_diagonal` | `false` | `true` ise 45° oktilineer adımlar etkinleşir. |
| `allow_vias` | `true` | Katman geçiş via izni (tek katmanda otomatik kapalı). |
| `heuristic_weight` | `1.0` | A* sezgi ağırlığı (`>= 0`; `lee` her zaman `0` kullanır). |
| `pad_radius_mm` | `0.25` | Bileşen pinleri için bakır pad yarıçapı `[0, 25]` mm. |
| `max_ripup_passes` | `12` | En fazla sök-yeniden-yönlendir geçişi (`0..=100`). |
| `pin_keepout_penalty_mm` | `0.30` | Yabancı pin çevresi yumuşak kaçınma cezası (`>= 0`). |
| `layer_directions` | `[]` | Boşsa çok katmanda `[Horizontal, Vertical, ...]`. |
| `routable_layers` | `[]` | Boşsa karttaki tüm bakır katmanları (`0..n_cu`). |
| `exclude_ground` | `false` | `true` ise toprak ağları atlanır (pad'ler yine korunur). |
| `exclude_nets` | `[]` | Ek hariç tutulan ağ adları (büyük/küçük harf duyarsız). |
| `max_grid_cells` | `2_000_000` | Bellek taşmasını önleyen sert ızgara hücresi üst sınırı. |

Bağımsız yönlendirme dosyası şema sürümü: `detforge.studio.pcb-routing/v1`
(`RoutedBoard::to_file_json_pretty` / `RoutedBoard::from_file_json`, `deny_unknown_fields`).

---

## 3. Bağımsız doğrulama (`RoutedBoard::verify`)

`RoutedBoard::verify(&board, &placement)` yönlendiricinin iç ızgarasından bağımsız olarak
sürekli 2B geometri ve ayrık küme (Union-Find) grafı ile şunları denetler:

1. `Board::check_trace` (minimum / net sınıfı / maksimum iz genişliği) ve `Board::check_via`
   (delik, çap, halka, en-boy oranı, kör/gömülü katman aralığı).
2. Dış çerçeve (`edge_clearance_mm`) ve tüm kesik/montaj delikleri (`min_hole_to_copper_mm`)
   boyunca sürekli doğru parçası boşluğu.
3. Farklı ağlara ait tüm iz–iz, iz–via, via–via, iz–pad ve via–pad çiftleri için kısa devre
   (`ShortCircuit`) ve `max(clr_a, clr_b)` boşluk (`TraceClearance`) denetimi.
4. `allow_via_in_pad == false` iken aynı ağ pad'i üzerine via yerleştirilmesi (`ViaInPad`).
5. Her etkin ağın tüm pinlerinin iz ve via grafında tek bağlı bileşende toplanması
   (`UnconnectedNet`).

---

## 4. Örnekler ve testler

- Hazır küçük 2 katmanlı kart kıyaslaması: `df_pcb::small_2layer_crossing_benchmark()`
  (24 × 18 mm, 7 bileşen — üst/alt yüz karma, montaj deliği, 6 ağ / 17 pin / 11 bağlantı,
  zorunlu kesişim ve katman geçişli).
- LYSO SiPM + Fast TIA 2 katmanlı taşıyıcı örnek dosyaları:
  - Kart: `examples/pcb/tia_2layer_board.dfpcb.json`
  - Yerleşim: `examples/pcb/tia_2layer_placement.dfplace.json`
- Bütünleşik test paketi: `crates/df-pcb/tests/routing.rs` (`cargo test -p df-pcb`).

---

## 5. Bilinen sınırlar

- **Tek tip ızgara çözünürlüğü**: Yönlendirici tek tip Kartezyen ızgara kullanır; çok ince
  adımlı BGA/QFN (`< 0.5 mm` pin aralığı) kartlarda daha küçük `grid_pitch_mm` seçilmesi
  gerekir ve `max_grid_cells` bellek sınırına takılabilir.
- **Dairesel pad yaklaşımı**: tam footprint pad geometrisi henüz şemada bulunmadığı
  için pin pad'leri `pad_radius_mm` yarıçaplı dairesel bakır olarak modellenir; dikdörtgen
  veya uzun SMD pad'ler için adımında gerçek pad şekli bağlanacaktır.
- **İz itme / kaydırma (push-and-shove) yok**: Tıkanıklık çözümlemesi sök-ve-yeniden-yönlendir
  ve geçmiş cezası ile yapılır; sürekli uzayda iz kaydırma veya diferansiyel çift / uzunluk
  eşleme (length matching) kapsamı dışındadır.
- **Bakır dolgu (copper pour / polygon zone) ve termal bağlantı**: Toprak ağları iz + via
  olarak yönlendirilir veya `exclude_ground: true` ile hariç tutulur; düzlem dolgu üretimi
  sonraki adımlara bırakılmıştır.
- **Kör/gömülü via boşluğu**: `allow_blind_buried == true` çok katmanlı kartlarda iç
  `via_blocked` haritası muhafazakâr biçimde tüm katmanları korur; geçersiz via üretmez ama
  çok yoğun 4+ katmanlı kartlarda katman kullanımını kısıtlayabilir.
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
