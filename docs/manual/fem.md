# FEM multiphysics (E1): elektrostatik, ısı, yapısal

DetForge Studio'nun kendi sonlu eleman çözücüsü (`df-fem`) üç problemi çözer: elektrostatik (alan + ağırlık
potansiyeli → Shockley–Ramo darbesi), ısı iletimi (kararlı veya zamana bağlı) ve doğrusal elastisite. Eleman tipi
P1 tetrahedron. Seyrek sistemler IC(0) ön koşullu eşlenik gradyan (PCG) ile çözülür. Problem projedeki `physics`
bloğuyla tanımlanır; çözüm orkestratörde önbellekli `0_fem_*` aşamalarında yapılır.

```
physics ─► ağ (box | cylinder | Gmsh .msh v4) ─► 0_fem_heat ─► 0_fem_structural (termal genleşme)
                                              │             └► sensör aşaması (SiPM V_br(T))
                                              └► 0_fem_electrostatics ─► Ramo darbesi (+ SPICE PWL)
```

## 1. `physics` bloğu

```json
"physics": {
  "mesh": {"kind": "box", "size_mm": [20, 20, 1.6], "cells": [40, 40, 8]},
  "regions": [{"tag": 2, "min_mm": [8.5, 8.5, 1.2], "max_mm": [11.5, 11.5, 1.6]}],
  "materials": {
    "1": {"name": "FR4", "k_w_mk": 0.3, "young_pa": 2.2e10, "poisson": 0.15, "alpha_per_k": 1.4e-5},
    "2": {"name": "Si (SiPM die)", "k_w_mk": 150, "power_w": 0.03, "young_pa": 1.3e11, "poisson": 0.27, "alpha_per_k": 2.6e-6}
  },
  "heat": {
    "boundaries": {"5": {"type": "convection", "h_w_m2k": 400, "t_ambient_k": 298.15}},
    "sensor_region": 2
  },
  "structural": {"constraints": {"5": [null, null, 0], "1": [0, null, null], "3": [null, 0, null]}}
}
```

| alan | anlamı |
|---|---|
| `mesh` | `box` (`size_mm`, `cells`), `cylinder` (eksen z; `r_inner_mm`, `r_outer_mm`, `height_mm`, `cells` = [radyal, açısal, eksenel]) veya `gmsh` (`path` proje köküne göre, `..` yasak; `unit` m/mm/cm/um, varsayılan mm) |
| sınır etiketleri | box: 1/2 = x−/x+, 3/4 = y−/y+, 5/6 = z−/z+. Silindir: 1 iç, 2 dış, 3 z = 0, 4 z = yükseklik. Gmsh: fiziksel yüzey grupları |
| `regions` | eleman ağırlık merkezine göre bölge etiketi verir; sırayla uygulanır, sonraki kutu kazanır. Başlangıçta her eleman bölge 1 |
| `materials` | bölge etiketi → özellikler. Her problem yalnız kendi alt kümesini ister: elektrostatik `eps_r` (+ `charge_density_c_m3`), ısı `k_w_mk` (+ geçici çözümde `rho_cp_j_m3k`, kaynak için `power_w`, toplam güç hacme düzgün dağıtılır), yapısal `young_pa`, `poisson` (+ termal genleşme için `alpha_per_k`) |
| `electrostatics` | `electrodes` (sınır etiketi → V), `readout` (ağırlık potansiyeli elektrodu; varsayılan en büyük \|V\|), `semiconductor` (`silicon`, `cdte`, `hpge`; örnek Ramo darbesi için), `deposit_mm`, `edep_kev` (varsayılan 59.5) |
| `heat` | `boundaries`: `temperature` (`t_k`), `flux` (`q_w_m2`, dışarı pozitif), `convection` (`h_w_m2k`, `t_ambient_k`); etiketsiz sınırlar yalıtılmış. `transient` (`dt_s`, `steps`, `initial_k`; geri Euler) yoksa kararlı hal. `sensor_region`: bu bölgenin hacim ortalaması sensör sıcaklığı olur ve `sensor.temperature_k` değerini geçersiz kılar (SiPM kırılma gerilimi ısıyı izler) |
| `structural` | `constraints`: sınır etiketi → [ux, uy, uz] mm (`null` = serbest); `tractions_pa`; `reference_temperature_k` (gerilmesiz sıcaklık, varsayılan 298.15). Isı çözümü varsa termal şekil değiştirme otomatik eklenir |

Doğrulama hataları noktalı alan yoluyla gelir (`physics.heat.boundaries.5`), CLI çıkış kodu 2.

## 2. Çalıştırma

```bash
df-studio fem examples/fem_cdte_detector.dfproj.json            # yalnız FEM aşamaları
df-studio fem examples/fem_sipm_heating.dfproj.json --json -o physics.json
df-studio run examples/fem_sipm_heating.dfproj.json --lod 0 --spice behavioral   # tam çalışma + FEM
```

- `fem`: aşama durumu ve özet (bölge sıcaklıkları, sensör sıcaklığı, en büyük yer değiştirme ve von Mises
  gerilmesi, potansiyel aralığı, Ramo darbesi). `--set K=EXPR` parametreleri değiştirir.
- `run`: fizik bloğu olan projede FEM aşamaları önce çalışır; ısı → sensör kuplajı spektrumu etkiler
  (örnekte sensör 308 K, fotopik 300 K'ye göre ~%15 düşük).
- Önbellek: ağ + ilgili malzeme/sınır alt kümesi anahtara girer. Yalnız yapısal kısıtı değiştirmek ısı
  çözümünü yeniden kullanır.

API (df-server, 8787): `POST /api/fem` (gövde = proje, `physics` bloğu zorunlu, yoksa 422) → `{job_id}`;
`GET /api/job/{id}` → `result.physics`. İptal ve `/api/jobs` diğer iş türleriyle ortaktır.

## 3. UI: "FEM Physics" sekmesi

- **Run FEM only**: yüklü projeyi `/api/fem` iş kuyruğuna gönderir. Fizik bloklu bir projede normal çalışma
  da sekmeyi doldurur.
- Metrik kartları: ısı (sensör ya da en yüksek sıcaklık, toplam güç, tetra sayısı), yapısal (en büyük yer
  değiştirme, von Mises), elektrostatik (en büyük alan, potansiyel aralığı, PCG iterasyonu), Shockley–Ramo
  (indüklenen yük, taşıyıcı toplanma süreleri).
- Sol: **kesit renk haritası**. y = merkez düzlemi (yatay x, düşey z), gerçek en-boy oranıyla çizilir;
  viridis renk ölçeği ve renk çubuğu (min/max). Ağın dışındaki noktalar saydamdır.
- Sağ: **çizgi grafiği**. Sınır kutusu merkezinden x veya z boyunca.
- Açılır listelerden nicelik seçilir: sıcaklık, yer değiştirme, von Mises, potansiyel, |E|.
- Doğrudan bağlantı: `/#fem`.

## 4. Doğruluk, benchmark durumu (`f`, `p`) ve performans

- Doğrulama sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.
  `cargo run --release -p df-fem --example fem_convergence -- out.json`.
- Doğrulama sonuçları yakında yayımlanacak doğrulama makalesinde raporlanacaktır.
- **Birim testleri (benchmark dışı):** Elastisite Euler–Bernoulli ankastre kiriş uç sehimine yakınsar (kiriş yaklaşımı, tam 3B çözüm değil). Zamana bağlı ısı yarı-sonsuz levha `erfc` çözümüyle karşılaştırılır.
- **Performans:** `101 400` tetralı elektrostatik: IC(0)-PCG `39` iterasyon, toplam `0.10 s` (release).

**Sınırlar:**
- Yalnız P1 elemanlar var; varsayılan elektrostatik alan eleman-sabittir (elektrot yüzünde hassas `E_z` gerekiyorsa `FemField::with_recovery` PPR açılmalı veya yüzey ağı inceltilmelidir).
- Malzemeler doğrusal ve izotrop; ışınım ve sıcaklığa bağlı `k(T)` yok (**ÖLÇÜLMEDİ**).
- Isıl genleşme tek yönlü kuplajlı (yapısal → ısı geri beslemesi yok).
- Elektrostatikte iletken hacim yok; elektrotlar sınır yüzeyleridir.
- Ağ inceltmede en-boy oranını koruyun. Kesitte tek eleman bırakıp yalnız bir yönde inceltilen ağ, kaynaklı
  ve konveksiyonlu sınırda O(h) enine hata verir.
- Gmsh yolu proje dosyasının klasörüne değil, proje köküne (çalışma dizini) göre çözülür.
- **3B Doğrusal Olmayan Tükenme (Depletion) Çözücüsü (`electrostatics::solve_depletion_3d`):** Yarı iletken p-n / Schottky dedektörleri (Si, CdTe, HPGe) için kısmi ve tam tükenme uzay-yükü Poisson problemini (`-∇·(ε₀ ε_r ∇V) = ρ(V)`) engel-projeksiyonlu Picard iterasyonuyla çözer ve tükenmiş hacim kesrini döndürür.
