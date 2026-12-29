# Gerber RS-274X, Excellon Delik ve SVG Önizleme (`df-pcb::gerber`)

## Amaç

Yönlendirilmiş ve DRC'den geçmiş bir kartı (`Board` + `Placement` + `RoutedBoard`) üretime hazır **Gerber RS-274X** katman dosyalarına (`F_Cu.gtl`, `B_Cu.gbl`, `Edge_Cuts.gm1`, `F_SilkS.gto`), metrik **Excellon NC delik dosyasına** (`drill.drl`) ve bağımsız **SVG kart/şematik önizlemelerine** (`render_board_svg`, `render_schematic_svg`) dönüştürür.

## Çalışan Örnek ve Test

```bash
cargo run -p df-pcb --example tia_to_gerber
cargo test -p df-pcb --test gerber
```

## Biçim Ayrıntıları, Doğrulama Durumu ve Sınırlar

- **Gerber RS-274X:** Metrik (`%MOMM*%`), `4.6` sabit noktalı koordinat (`%FSLAX46Y46*%`), koyu polarite (`%LPD*%`), yuvarlak açıklık tablosu (`%ADD10C,...*%`), `D01`/`D02`/`D03` çizim/flaş komutları ve `M02*` sonlandırma (`gerbv` ve KiCad GerbView ile uyumlu).
- **Excellon:** `M48`, `METRIC,TZ`, çap bazlı deterministik takım tablosu (`T1C...`), `G90`/`G05`, `X...Y...`, `M30`.
- Doğrulama sonuçları yakında yayımlanacak makalede raporlanacaktır.
- **Sınırlar (bu modül; PCB Editörü için bkz. [`pcb-editor.md`](pcb-editor.md)):** Lehim maskesi (`F.Mask`/`B.Mask`), lehim pastası (`F.Paste`), bakır dökümü (`G36`/`G37` poligon dolgu) ve dairesel yay (`G02`/`G03`) komutları bu sürümde üretilmez; eğri kesikler çokgen segmentlerle dışa aktarılır. Etkileşimli UI PCB sekmesi henüz bağlı değildir (bkz. [`pcb.md`](pcb.md)).
