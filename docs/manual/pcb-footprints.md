# PCB Footprint Kütüphanesi ve KiCad `.kicad_mod` İçe Aktarma (`df-pcb::footprint`)

## Amaç

Yerleşik standart bileşen footprint kütüphanesi (`0402`, `0603`, `0805`, `SOT-23`, `SOIC-8`, `SiPM 3×3 mm`, parametrik `N×M` SiPM pad dizisi) ile KiCad `.kicad_mod` S-ifade dosyalarını ayrıştırma (`parse_kicad_mod`) ve yazma (`write_kicad_mod`) işlevlerini sağlar. Tüm footprint'ler `to_component_footprint` ile doğrudan yerleşim yönlendirme ve DRC motorlarına bağlanır.

## Desteklenen Formatlar

- **KiCad 6/7/8:** `(footprint "<ad>" ...)` — `pad` (`smd`, `thru_hole`, `np_thru_hole`; `rect`, `roundrect`, `circle`, `oval`), `at`, `size`, `drill` (dairesel ve oval), `roundrect_rratio`, `layers`, `fp_rect`/`fp_line` (`F.CrtYd` / `B.CrtYd`), `descr`, `tags`.
- **KiCad 5 (eski biçim):** `(module <ad> ...)` — aynı pad ve courtyard ayrıştırmasıyla geriye dönük uyumlu.
- **Örnek dosya:** `examples/pcb/sipm_array_2x2.kicad_mod`.

## Doğrulama ve Sınırlar

```bash
cargo test -p df-pcb --test footprints
```

- **Sınırlar:** Özel çokgen (`custom`) pad şekilleri, 3B `.step` model referansları, pasta/maske yerel marjları ve grafik çizim öğeleri (`fp_arc`, `fp_poly`) yalnızca yoksayılır; elektriksel pad geometrisi ve courtyard dikdörtgeni korunur.
- Kırık parantez, kapanmamış tırnak, negatif/NaN boyut, delik çapı ≥ pad boyutu veya padsız dosya gibi hatalı girdiler panik atmadan yapısal `Vec<DfError>` ile reddedilir.
