# 3D CAD motoru: ilkeller, dönüşümler, CSG boolean, özellik ağacı, montaj ve WebGL1 UI (`df-cad`)

`df-cad` crate'i parametrik katı ilkel şekilleri dışa dönük (outward CCW) kapalı üçgen ağlara (`TriMesh`)
dönüştürür, 3B afin dönüşümleri uygular, kapalı üçgen ağlar üzerinde CSG boolean (`birleşim`, `fark`, `kesişim`)
işlemlerini yürütür, 2B çizim profillerinden `extrude`/`revolve`, dışbükey kenar `chamfer` ve doğrusal/ızgara/dairesel
dizi (`pattern`) adımlarını içeren parametrik özellik ağaçlarını yeniden üretir, `.dfproj` geometri düğümlerini dünya
koordinatlarında tesselleştirip topolojik/geometrik watertight doğrulaması yapar, çok parçalı montaj iskeleti (`assembly`)
sunar ve `ui/cad3d.js` üzerinden harici kütüphanesiz WebGL1 görüntüleyiciye bağlanır. Tüm uzunluklar `mm`, alanlar
`mm²`, hacimler `mm³` birimindedir. Hiçbir açık işlev hatalı veya sonlu olmayan girdilerde paniklemez.

---

## 1. İlkel şekiller (`Primitive`)

| Şekil | Parametreler ve girdi sınırları | Topoloji (`V - E + F`) | Analitik hacim / alan |
|---|---|---|---|
| `Box` | `x_mm, y_mm, z_mm > 0` (merkez orijin) | `V=8, E=18, F=12` (`χ = 2`) | `x·y·z` / `2(xy + yz + zx)` (tam eşleşme) |
| `Prism` / `HexPrism` | `sides ≥ 3`, `circumradius_mm > 0` (veya `across_flats_mm > 0`), `length_mm > 0` | `V=2N+2, E=6N, F=4N` (`χ = 2`) | `½ N R² sin(2π/N) L` (poligon için tam eşleşme) |
| `Cylinder` | `radius_mm > 0`, `length_mm > 0`, `radial_segments ≥ 3` (varsayılan `64`) | `V=2N+2, E=6N, F=4N` (`χ = 2`) | `π R² L` / `2π R(R + L)` (`O(1/N²)` yakınsama) |
| `Sphere` | `radius_mm > 0`, `lon_segments ≥ 3` (`48`), `lat_segments ≥ 2` (`24`) | `V=2+(M−1)N, F=2N(M−1)` (`χ = 2`) | `(4/3)π R³` / `4π R²` (`O(1/N²)` yakınsama) |
| `Torus` | `major_radius_mm > minor_radius_mm > 0`, `major_segments ≥ 3` (`48`), `minor_segments ≥ 3` (`24`) | `V=N·M, E=3NM, F=2NM` (`χ = 0`, genus 1) | `2π² R r²` / `4π² R r` (`O(1/N²)` yakınsama) |

Geçersiz, sıfır/negatif veya sonlu olmayan (`NaN`/`Inf`) boyutlar ve kendi kendini kesen torus (`minor_radius_mm >= major_radius_mm`)
panik üretmeden `Err(String)` ile reddedilir.

---

## 2. 3B dönüşümler (`Transform3D` ve `TransformOp`)

`df-cad::transform` modülü, tekil olmayan tüm 3B afin dönüşümleri (`p' = linear · p + translation`) destekler:

- **Rijit dönüşümler:** `Transform3D::translation`, `rotation_x_deg`, `rotation_y_deg`, `rotation_z_deg`,
  `rotation_euler_deg` (`Rz · Ry · Rx`, `GeometryNode::rotation_deg` ile özdeş), `rotation_axis_angle_deg`
  (Rodrigues formülü). Rijitlik `is_rigid(tol)` ile doğrulanabilir (`det = +1`, hacim ve alan korunur).
- **Ölçekleme ve ayna yansıması:** `scale([sx, sy, sz])`, `uniform_scale(s)`, `mirror(plane_point_mm, plane_normal)`
  (Householder yansıması, `det = -1`) ve genel 4×4 homojen matris (`from_matrix4` / `to_matrix4`).
- **Yönelim ve hacim ölçekleme yasası:** `determinant() < 0` olan ayna/negatif ölçekleme dönüşümleri
  `TriMesh::transform(&tf)` sırasında üçgen sarımını (`[a, b, c] → [a, c, b]`) otomatik ters çevirir; böylece
  dışa dönük normaller korunur ve işaretli hacim her zaman `V(T(M)) = |det(T)| · V(M) > 0` yasasına uyar.
- **Bileşim ve ters:** `a.then(&b)` önce `a`'yı, ardından `b`'yi uygular; `inverse()` tekil olmayan her dönüşümün
  tam tersini döner. Serileştirilebilir `TransformOp` ve `compose_ops(&[TransformOp])` bildirim tabanlı CSG
  ağaçlarında kullanılır.
- Sıfır ölçek, sıfır uzunluklu eksen/normal, tekil matris (`|det| <= 1e-15`), projektif son satır (`!= [0, 0, 0, 1]`)
  veya sonlu olmayan (`NaN`/`Inf`) girdiler `Err(String)` döner.

---

## 3. Ağ CSG boolean işlemleri (`df-cad::boolean`)

Kapalı, dışa dönük 2-manifold ağlar üzerinde üç temel katı boolean işlemi sunulur:

- `mesh_union(a, b)` / `BooleanOp::Union` (`A ∪ B`)
- `mesh_difference(a, b)` / `BooleanOp::Difference` (`A \ B`)
- `mesh_intersection(a, b)` / `BooleanOp::Intersection` (`A ∩ B`)
- Yapılandırılabilir sürüm: `mesh_boolean_with_options(a, b, op, &BooleanOptions)` (`weld_tol_mm`, `validate_output`).
- Nokta-katı üyeliği: `point_winding_number(mesh, p)` (Van Oosterom–Strackee kesin katı açı genelleştirilmiş sarım
  sayısı) ve `mesh_contains_point(mesh, p)`.

### Algoritma özeti (yüzey eş-inceltme / corefinement)

1. Girdi ağları `ensure_watertight()` ile doğrulanır (kanonik boş küme `TriMesh::default()` küme cebirine uyar).
2. Çakışan sınır kutusu üzerinde 3B ızgara hızlandırmasıyla aday üçgen çiftleri deterministik sırada toplanır.
3. Kesişen üçgen çiftlerinde hem düzlem-kenar kesitleri hem eş-düzlemli (coplanar) Sutherland–Hodgman çokgen
   çakışmaları hesaplanır; uç noktalar yalnızca geçerli kesişim aralıklarında 27-komşulu `VertexPool`'a eklenir.
4. Küresel doğru-parçası bölme (global point-on-segment splitting) ve 2B iç kesişim bölmesiyle komşu yüzlerin ortak
   kenarları ve kesişim dikişleri özdeş köşe zincirlerine bölünür (T-birleşimi sıfır).
5. Etkilenen her üçgen kendi ortonormal 2B düzleminde kısıtlı üçgenleme (sınır zinciri bölme, iç köşe ekleme,
   Anglada boşluk yeniden üçgenlemesi + kalite sıralı kulak kesme ve kısıtsız Lawson Delaunay çevirmeleri) ile
   bölünür.
6. Alt üçgenler önce kesin eş-düzlemli eşleşme (`CoplanarSame` / `CoplanarOpposite`), ardından bariyer-dışı yama
   yayılımı (flood-fill) ve genelleştirilmiş sarım sayısı ile (`Inside` / `Outside`) sınıflandırılır; bu sayede
   içi boş kabuklar (iç boşluklu çok bileşenli katılar) ve genus ≥ 1 yüzeyler doğrudan desteklenir.
7. Tam CSG doğruluk tablosuna göre üçgenler seçilip yönlendirilir, kullanılmayan köşeler sıkıştırılır ve boş olmayan
   çıktılar `ensure_watertight()` ile doğrulanır.

### CSG ağacı ve `.dfcad.json` biçimi

`CsgNode` (`Primitive`, `Transform`, `Boolean`) ve `CadCsgFile` (`schema_version: "detforge.studio.cad-csg/v1"`,
`deny_unknown_fields`) parametrik katı parçaların bildirim tabanlı tanımlanmasını sağlar.

- Örnek dosya: `examples/cad/collimator_housing.dfcad.json` — `30 × 30 × 25 mm` zırh bloğu içinden `10 × 10 × 15 mm`
  kristal yuvası, `6 mm` çaplı ön kolimatör deliği ve iki `3 mm` montaj deliği çıkarılmış genus-3 (`χ = -4`) dedektör
  gövdesi.

---

## 4. Ağ doğrulama ve hacim korunumu testleri

`MeshValidation` her ağ için kenar/köşe manifoldluğunu (`boundary_edges == 0`, `non_manifold_edges == 0`,
`inconsistent_winding_edges == 0`, `non_manifold_vertices == 0`), dejenereliği (`area >= 1e-12 mm²`),
Euler–Poincaré karakteristiğini (`χ = V_used − E + F`) ve işaretli hacmi (`signed_volume_mm3 > 0`) denetler.

`crates/df-cad/tests/booleans_and_transforms.rs` aşağıdaki hacim korunumu ölçütlerini test eder:
- **Kapsama–dışlama:** `V(A ∪ B) + V(A ∩ B) = V(A) + V(B)`
- **Fark–kesişim bölüşümü:** `V(A \ B) + V(A ∩ B) = V(A)` ve `V(B \ A) + V(A ∩ B) = V(B)`
- **Ayrık birleşim bölüşümü:** `V(A ∪ B) = V(A \ B) + V(B \ A) + V(A ∩ B)`
- **Eş-düzlemli / temaslı durumlar:** özdeş ağ (`A op A`), 90° döndürülmüş çapraz köşegenli özdeş küp, yüz paylaşan
  bitişik bloklar, kör kristal yuvası (blind pocket).
- **Çok bileşenli ve zincirli işlemler:** ayrık katılar, içi boş küresel kabuk (`R=10 \ R=6`), kabuğun yarım küre
  kabuğuna kesilmesi (`V = ½(V_outer − V_inner)`).
- **Eğri yüzeyli katılar ve genus değişimi:** kolimatör deliği (`χ: 2 → 0`), eğik delik, Steinmetz çift silindiri
  (`≈ (16/3)R³`), yarı torus (`χ: 0 → 2`, `½ V_torus`), kesişen küre merceği.
- **Dönüşüm eşdeğişirliği:** `V(T(A) op T(B)) = V(A op B)` (rijit) ve `V(S(A) op S(B)) = |det(S)| · V(A op B)`
  (ayna/negatif ölçekleme dahil).
- **Örnek gövde ve STL gidiş–dönüşü:** `examples/cad/collimator_housing.dfcad.json` kesin poligonal hacim eşleşmesi
  ve `f32` ikili STL gidiş–dönüşü.

---

## 5. `.dfproj` ve STL dönüşümü

- `project_geometry_to_watertight_meshes(&project, &TessellationOptions::default(), Some(project_root))`:
  projedeki tüm parametre ifadelerini çözer, `Box`, `Cylinder`, `HexPrism` ve `ExternalCad` (STL/STEP) düğümlerini
  üretir, `rotation_deg` (XYZ Euler) ve `position_mm` dönüşümlerini uygular ve her düğümde `ensure_watertight` doğrular.
- `TriMesh::to_binary_stl()` ve `TriMesh::from_loaded_mesh(&loaded, weld_tol_mm)` ile `df-cad-bridge` arasında
  çift yönlü dönüşüm yapılır (`f32` ikili STL yuvarlaması için önerilen `weld_tol_mm = 1e-4` – `1e-5 mm`).

---

## 6. Parametrik özellik ağacı (`df-cad::feature_tree`)

`df-cad::feature_tree` modülü, `df-schema` parametre ifadelerine (`ParameterDef`, `ParamExpr`) bağlı, sıralı ve
bastırılabilir (`suppressed`) adımlardan oluşan parametrik CAD özellik ağaçları (`FeatureTree`,
`schema_version: "detforge.studio.cad-feature-tree/v1"`, `deny_unknown_fields`) sağlar:

| Özellik (`FeatureOp`) | Doğrudan işlev | Geometri / Topoloji özeti |
|---|---|---|
| `Extrude` | `extrude_polygon` | 2B çokgen profili (`Sketch2D`: dış döngü + isteğe bağlı iç delikler) `Xy`/`Xz`/`Yz` düzleminde `depth_mm > 0` boyunca uzatır; Eberly delik köprüleme + kalite sıralı kulak kesme üçgenlemesi; kesin hacim `(A_dış − Σ A_delik)·h`, `χ = 2 − 2H`. |
| `Revolve` | `revolve_polygon` | 2B `(r, z)` profilini (`r ≥ 0`, delikler `r > 0`) `X`/`Y`/`Z` ekseni etrafında `angle_deg ∈ (0, 360]` açıyla döndürür; eksene değen silindir/koni profillerinde paylaşılan eksen düğümleri, kısmi dönüşlerde otomatik başlangıç/bitiş kapakları; Pappus hacmine `O(1/N²)` yakınsama (`revolve_analytical_volume_mm3`). |
| `Chamfer` | `chamfer_mesh` | Seçilen keskin dışbükey kenarlara (`AllConvex`, `Top`, `Bottom`, `AxisAligned`, `Plane`, `BoundsBox`; varsayılan eşik `min_angle_deg = 30°`) eşit bacak mesafeli (`distance_mm`) pah kırar; eş-doğrusal alt kenarları otomatik birleştirir, içbükey duvar birleşimlerinde aşırı kesmeyi (`gouging`) engeller ve her adımda watertight doğrulaması yapar. 2B köşe pahı için `chamfer_polygon_2d` sunulur. |
| `LinearPattern` | `linear_pattern` | Katıyı `step_mm` vektörü boyunca `count ≥ 1` kez (isteğe bağlı `centered`) çoğaltır. |
| `GridPattern` | `grid_pattern` | Katıyı `count_u × count_v` 2B ızgarada (`step_u_mm`, `step_v_mm`, `centered`) çoğaltır (ör. sintilatör kristal dizileri). |
| `CircularPattern` | `circular_pattern` | Katıyı `(axis_origin_mm, axis_dir)` ekseni etrafında `total_angle_deg ∈ (0, 360]` boyunca `count` kez döndürerek çoğaltır (tam 360°'de `360°/count` adımıyla çakışmasız; kısmi yayda uç noktalar dahil `total_angle_deg/(count−1)`). |
| `Primitive` / `Transform` / `Boolean` | `ParamPrimitive`, `ParamTransformOp`, `BooleanOp` | Tüm ilkel şekiller, 3B dönüşümler ve CSG boolean işlemleri özellik ağacı içinde `ParamExpr` ifadeleriyle doğrudan kullanılabilir. |

- **Birleştirme kipleri (`PatternMerge`):** `Union` (varsayılan) ayrık sınır kutulu örnekleri doğrudan hızlı birleştirir,
  temas eden veya örtüşen örneklerde kesin CSG `Union` uygular; `Compound` yalnızca kesinlikle ayrık çok bileşenli
  bileşikler için kullanılır ve örtüşmede hata döner.
- **Parametrik yeniden üretim ve bastırma:** `FeatureTree::rebuild()` ve `rebuild_with_overrides(&overrides)` tüm
  zincirli türetilmiş parametre ifadelerini (`pitch`, `housing_x`, `housing_y`, `housing_h` vb.) baştan çözer, her adımı
  sırayla yeniden oluşturur, her adımda `ensure_watertight()` ve `FeatureStepReport` kaydı üretir ve deterministik
  (bit-bit aynı) ağ döner. `set_suppressed(id, true)` bir üretici adımı boş kümeye, bir değiştirici/boolean adımı ise
  hedef girdisine indirgeyerek alt akışı bozmadan devre dışı bırakır.
- **Örnek dosya:** `examples/cad/scintillator_array_housing.dfcad_tree.json` — parametrik 2B `extrude` dış gövde,
  üst kenar `chamfer`, 2B `grid-pattern` sintilatör kristal yuvaları, `revolve` arka montaj yakası ve `circular-pattern`
  cıvata deliklerini birleştiren dedektör gövdesi (`crates/df-cad/tests/feature_tree.rs` içinde parametre değiştirme,
  bastırma, kesin hacim, Euler karakteristiği ve STL gidiş–dönüşü ile doğrulanır).

---

## 7. Çıktılar, Montaj ve Doğrulama / Benchmark Durumu

- **Çıktılar (kısmi):**
  - İkili ve ASCII **STL** gidiş–dönüşü mevcuttur (`TriMesh::to_binary_stl()`, `df-cad-bridge` üzerinden `load_stl`).
  - **OBJ**, **GDML** (Geant4 doğrudan XML) ve **`df-cad → df-fem` tetrahedron ağ üreticisi** henüz uygulanmamıştır (**planlı / ÖLÇÜLMEDİ**).
- **Montaj (iskelet):**
  - `df-cad::assembly` (`Assembly`, `AssemblyBuilder`, `Component`, `Material`, `assembly_from_project`, `generate_g4_geometry`, `generate_lod0_geometry`) ve CLI komutu `df-studio assembly <project.dfproj.json> [--lod auto|0|1|2|3] [--json]` mevcuttur.
  - Örnek proje: `examples/assembly_example.dfproj.json` (tüm workspace `.dfproj` örnekleriyle birlikte watertight ağ doğrulama testlerinden geçer).
  - **Dürüst sınır:** Mevcut `generate_g4_geometry` ve `generate_lod0_geometry` işlevleri sabit `1.0 mm` `G4Box` katısı ve basitleştirilmiş yerleşik malzeme listesi üreten bir iskelettir; tam parça şekli ve katalog malzeme bağlaması henüz tamamlanmamıştır.
- **Çalışan örnekler ve doğrulama / benchmark durumu:**
  - Örnekler: `examples/cad/collimator_housing.dfcad.json` (CSG), `examples/cad/scintillator_array_housing.dfcad_tree.json` (12 adımlı, 18 parametreli özellik ağacı), `examples/assembly_example.dfproj.json` (`df-studio assembly`), ve 3B sekmesi `🌳 Özellik Ağacı` (`POST /api/cad-feature-tree`).
  - Testler: `cargo test -p df-cad` (`primitives_and_validation`, `booleans_and_transforms`, `feature_tree`, `assembly`).
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.

---

## 8. Bilinen sınırlar

- **Girdi önkoşulu:** Boolean ve `chamfer_mesh` işlemleri kendi kendini kesmeyen (self-intersection içermeyen), kapalı
  ve dışa dönük 2-manifold ağlar gerektirir (`ensure_watertight`). Topolojik olarak kapalı ancak uzayda kendi içinden
  geçen genel dış STL ağları için üçgen–üçgen öz-kesişim testi yapılmaz.
- **2B çizim ve `revolve` sınırları:** 2B profiller basit (kendini kesmeyen) çokgenler olmalıdır; iç delikler dış
  döngünün kesinlikle içinde ve birbirinden ayrık olmalıdır. `revolve_polygon` için tüm köşeler `r ≥ 0` (delikler
  kesinlikle `r > 0`) olmalıdır; eksen üzerinde yalnızca tek bir noktada teğet kalan çift-koni kıstırmalı profiller
  2-manifold olmadığından `ensure_watertight()` tarafından reddedilir.
- **3B `chamfer_mesh` kapsamı:** Yalnızca keskin **dışbükey** (convex) kenarlara eşit bacaklı düzlemsel pah uygular;
  içbükey (reflex) köşe dolguları veya kavisli `fillet` yüzeyleri kapsam dışıdır (yol haritası kararı: fillet yerine
  chamfer). Bir kenar boyunun veya duvar kalınlığının yarısını aşan aşırı büyük `distance_mm` değerleri katıyı
  bozabilir veya tamamen kesip atabilir; bu durumlarda işlev paniklemeden `Err` döner. Çok sık tessellenmiş eğri
  yüzey kenarlarının yanlışlıkla kesilmemesi için varsayılan `min_angle_deg = 30°` kullanılır.
- **Matematiksel olarak 2-manifold olmayan temaslar:** İki katının yalnızca tek bir kenar veya tek bir köşe boyunca
  değerek iki koni/dama tahtası sıkışması (pinched edge/vertex) oluşturduğu sonuçlar (ör. eşit yarıçaplı dik iki
  silindirin farkı `cyl_z \ cyl_y`) doğası gereği 2-manifold değildir; `validate_output: true` (varsayılan) ile
  panik üretmeden açıklayıcı `Err` döner.
- **Sayısal tolerans ve ölçek:** Varsayılan kaynak toleransı (`weld_tol_mm`) sahne köşegeni ve en kısa kenardan
  otomatik türetilir (`[2e-6, 1e-4] mm`, en kısa kenarın ≤ %1'i). `1e-5 mm`'den küçük özellikler veya çok aşırı
  en-boy oranlı (`> 10⁴`) ince üçgen şeritleri için açık `BooleanOptions::weld_tol_mm` ayarı gerekebilir.

---

## 9. WebGL 3B görüntüleyici ve özellik ağacı paneli

Workbench'in **3B Geometri & İzler** sekmesi (`ui/index.html`, `ui/cad3d.js`) harici üçüncü parti kütüphane (`three.js`
vb.) kullanmadan kendi **WebGL1** çizim motoru ve etkileşimli **Özellik Ağacı** paneliyle genişletilmiştir:

- **WebGL1 çizim boru hattı (`ui/cad3d.js`):**
  - İki özel GLSL ES 1.00 gölgelendirici programı: çift taraflı yönlü + ortam aydınlatmalı katı üçgen ağı (`aPosition`,
    `aNormal`, `aColor`, `uMVP`) ve aydınlatmasız çizgi programı (`gl.LINES`: koordinat eksenleri, referans ızgarası,
    tel kafes kenarları, kolimatör açıklığı, birincil ışın ekseni ve Geant4 parçacık izleri).
  - Üç geçişli çizim sırası (opak katılar → çizgiler/izler → yarı saydam kristal/zırh hacimleri) sayesinde Geant4
    parçacık izleri katı gölgeli kipte bile dedektör içinde görünür kalır.
  - Etkileşimler: sol sürükleme (yörünge döndürme), `Shift` + sürükleme veya sağ sürükleme (kaydırma / pan), fare
    tekerleği (yakınlaştırma), `Katı Gölgeli` / `Tel Kafes` geçişi, `Görünümü Sıfırla`, `PNG` dışa aktarma
    (`preserveDrawingBuffer: true`).
  - **Otomatik 2B yedek:** Tarayıcı veya başsız ortam WebGL1 bağlamı sunmazsa `canvas3d` üzerinde mevcut 2B tuval
    görüntüleyiciye sorunsuz düşer; araç çubuğundaki `WebGL` / `2D` rozeti etkin motoru gösterir.
- **Özellik Ağacı paneli ve sunucu uç noktaları (`df-server`):**
  - `GET /api/cad-feature-trees`: `examples/cad/` ve `library/user_cad/` altındaki `.dfcad_tree.json` dosyalarını
    listeler (ör. `examples/cad/scintillator_array_housing.dfcad_tree.json`).
  - `POST /api/cad-feature-tree`: güvenli çalışma alanı yolu veya satır içi `FeatureTree`, isteğe bağlı `overrides`
    (parametre değerleri), `suppressed` (bastırılacak adım kimlikleri) ve `preview_feature` (ara adım önizlemesi)
    alarak `df-cad::FeatureTree::rebuild_with_overrides` çalıştırır; ağ köşeleri, üçgenler, `MeshValidation` özeti
    (su geçirmezlik, hacim, alan, Euler karakteristiği `χ`) ve her adımın raporunu döner.
  - Arayüzde `🌳 Özellik Ağacı` düğmesi yan paneli açar: kullanıcı `.dfcad_tree.json` seçebilir, herhangi bir adıma
    tıklayarak ara adımın 3B ağını doğrudan WebGL'de önizleyebilir, bastırma kutusuyla adımları canlı açıp kapatabilir
    ve bağımsız sayısal parametreleri değiştirip `▶ Yeniden Üret` ile modeli yeniden oluşturabilir. Aktif bir CAD
    ağacı seçili değilse panel, açık `.dfproj` projesinin geometri ve zırhlama düğümlerini listeler (tıklayınca 3B
    sahnede vurgular) ve örnek CAD ağacını tek tıkla yükleme düğmesi sunar.
- **Bilinen sınırlar:**
  - WebGL1 yalnızca düz yüz normalleriyle (flat shading) çalışır; PBR/gölge haritası veya tarayıcı içinde etkileşimli
    2B çizim (sketch) düzenleyicisi kapsam dışıdır (parametre ve adım bastırma sunucu tarafında `df-cad` ile
    deterministik olarak yeniden üretilir).
  - Çok yoğun ağlarda (`> 2500` üçgen) katı gölgeli kipte tel kafes üst çizimi performans için gizlenir (`Tel Kafes`
    kipinde tüm kenarlar çizilir).
  - `POST /api/cad-feature-tree` yalnızca `.dfcad_tree.json` çalışma alanı dosyalarını veya geçerli satır içi
    `FeatureTree` belgelerini kabul eder; yol geçişleri (`..`) ve geçersiz parametreler paniksiz HTTP 400 ile reddedilir.
- **ISO 10303-21 STEP AP214 Dışa Aktarımı (`crates/df-cad/src/step.rs`):** `export_step_ap214(&mesh, part_name)` (`POST /api/cad-step` ve Python `detforge.export_step(...)`), herhangi bir `TriMesh`'i FreeCAD, Autodesk Fusion 360, SolidWorks ve COMSOL'da doğrudan açılan milimetre-birimli `FACETED_BREP` / `CLOSED_SHELL` STEP dosyasına dönüştürür.
