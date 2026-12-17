# PCB Bileşen Yerleşimi ve Rat's Nest (`df-pcb::placement`)

## Amaç

Kart çerçevesi ve delik/kesik kuralları (`Board`) içinde bileşenlerin deterministik tohumlu kuvvet tabanlı otomatik yerleşimini (`Placement::auto_place`), elle konumlandırma/kilitlemeyi (`place_manual`, `apply_manual_placements`, `move_component`, `rotate_component`, `snap_to_grid`) ve ağ bazlı minimum kapsayan ağaç (MST) rat's nest analizini (`Placement::ratsnest`) sağlar.

## Temel Özellikler

- **Deterministik tohumlu otomatik yerleşim:** `ForcePlacementConfig.seed` (`df_core::Rng`, Xoshiro256** + SplitMix64) ve kanonik `refdes` sıralaması sayesinde aynı tohum ve kurallar bit-birebir aynı yerleşimi üretir.
- **Elle konum ve kilitleme:** `locked = true` bileşenler (ör. SiPM optik penceresi, SMA konnektörü) otomatik yerleşim boyunca sabit kalır.
- **Rat's nest metrikleri:** Ağ başına Öklid MST uzunluğu, Manhattan MST uzunluğu, HPWL ve farklı ağların hava teli kesişim sayısı (`crossing_count`); `exclude_ground` ile toprak düzlemi filtrelenebilir.
- **Sürüm etiketli dosya:** `.dfplace.json` (`detforge.studio.pcb-placement/v1`).

## Doğrulama ve Sınırlar

```bash
cargo test -p df-pcb --test placement
```

- **Sınırlar:** Bileşen gövdeleri eksene/dönüşe hizalı dikdörtgen courtyard olarak modellenir; 3B yükseklik/mekanik kapak çakışması ve termal yayılım yerleşim kuvvetlerine dahil değildir. Aşırı sıkışık kartlarda (`toplam courtyard alanı > kart alanı`) çakışma sıfırlanamazsa `validate_against_board` yapısal `PlacementViolation` listesi döner.
