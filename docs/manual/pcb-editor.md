# PCB Editörü — Kullanım Kılavuzu

Bu sayfa **PCB Tasarımı** sekmesindeki editörü boş karttan üretim dosyasına kadar anlatır. 1–8. adımlardaki akış `tools/playwright_pcb_e2e.py` testiyle fare ve klavye kullanılarak baştan sona koşulur; dışa aktarılan dosyaların içeriği belgeyle karşılaştırılır.

> **Olgunluk:** `df-pcb` deneysel bir motordur. Üretime göndermeden önce Gerber dosyalarını bağımsız bir görüntüleyicide açın ve üreticinizin kurallarını girin.

İlgili sayfalar: [motor ve veri biçimi](pcb.md) · [kart simülasyonu](pcb-simulasyon.md) · [DRC](pcb-drc.md) · [Gerber](pcb-gerber.md) · [English](en/pcb-editor.md)

## Hızlı bakış

| Bölge | İçerik |
|---|---|
| Üst çubuk | Kart / Şema / İkisi görünümü, belge, Aç, Kaydet, geri al / yinele, Dolgu, DRC, net vurgusu, İçe Aktar, Dışa Aktar, Önizleme |
| Sol çubuk | Çizim araçları ve seçime uygulanan işlemler |
| Sağ panel | Katmanlar (görünürlük, saydamlık, etkin katman) ve seçilen öğenin özellikleri |
| Alt çubuk | İmleç konumu, birim (mm / mil), ızgara adımı, mıknatıs, etkin katman, iz ve via ölçüsü |

DRC düğmesindeki sayı etkin DRC ve ERC hatalarının toplamıdır. Kesikli çerçeve, kartın o sayımdan sonra değiştiğini ve yeni denetimin beklendiğini gösterir.

## 1. Yeni kart

**Belge** listesinden *Boş Kart (2 Katman)* seçin. Kart 60 × 40 mm açılır. Kart kenarını sol çubuktaki **Kart kenarını düzenle** aracıyla değiştirebilirsiniz. Kaydedilmemiş değişiklik varsa editör önce sorar.

## 2. Bileşen bulma

`A` tuşu bileşen aramasını açar.

1. **Kaynak** seçin: yerel kütüphane, KiCad, JLCSearch ya da EasyEDA/LCSC.
2. Aramayı yazıp `Enter`'a basın, sonuca tıklayın. Sembol, ölçülü kılıf, parametreler ve pin–pad tutarlılığı görünür.
3. **İndir ve Projeye Ekle** (yerel parçada **Projeye Ekle**) düğmesine basın. Parça bilgisayarınızdaki `library/user_parts/` klasörüne yazılır ve bundan sonra ağ olmadan da açılır.
4. Kart görünümündeyken parça imlece takılır: tıkla bırak, `R` döndür, `F` diğer yüz, `Esc` vazgeç. `Esc` parçayı kütüphaneden silmez.

- **JLCSearch yalnız arama yapar;** çizim vermez.
- **EasyEDA/LCSC varsayılan olarak kapalıdır.** Koşulları kişisel ve ticari olmayan kullanım içindir, yeniden dağıtımı yasaklar. Bu parçalar paylaşılan KiCad dosyalarına konmaz.
- Pin–pad uyuşmazlığı olan parça, siz açıkça onaylamadan eklenmez.

## 3. Şema ve netler

**Şema** görünümünde netleri kurun:

- `A` parçayı şemaya koyar, `W` tel, `L` net etiketi, `P` güç sembolü (GND, VCC, …).
- Aynı adlı iki etiket aynı nettir; tel çekmek gerekmez.
- **Numarala** `U?`, `R?` gibi referanslara numara verir.
- **Kartı güncelle…** farkları listeler. Yalnız işaretli satırlar uygulanır; `Ctrl+Z` tek adımda geri alır.

Yeni parçalar kart kenarının sağında bekler.

## 4. Yerleşim ve hava telleri

**Kart** görünümüne dönün. `M` parçayı taşır (izler kalır), `G` izleriyle birlikte sürükler, `L` kilitler. İnce gri çizgiler **hava telleridir**: henüz bakırla bağlanmamış bağlantıları gösterir. Bağlantı tamamlanınca kaybolurlar.

## 5. İki katmanlı yol ve via

1. `X` ile yol aracını açın, bir pad'e tıklayın.
2. Tıklayarak köşe ekleyin. `/` köşe yönünü, `C` 45° / yay köşeyi değiştirir. `Backspace` bir adım geri alır.
3. `V` via koyar ve diğer bakır katmana geçer.
4. Aynı netin pad'ine tıklayınca yol biter; `Enter` yolu açıkta bitirir.

| Kip | Davranış |
|---|---|
| İt-Kaydır (varsayılan) | Yabancı izleri iter; itemezse dolaşır |
| Dolaş (DRC) | Engellerin çevresinden geçer |
| Serbest | Boşluk ihlaline izin verir; ihlali DRC bulur |

`D` diferansiyel çift, `E` uzunluk ayarı aracıdır.

## 6. GND dolgusu

1. `Z` ile köşeleri tıklayın, `Enter` ile bitirin.
2. Net, katman, açıklık ve termal ölçüleri seçip **Oluştur ve Doldur** düğmesine basın.
3. Kart değiştikten sonra `B` tüm dolguları yeniden hesaplar.

Dolgu yabancı bakırdan açıklık kadar uzak durur, kendi netinin pad'lerine termal köprüyle bağlanır. **Dolgu, iz değişince kendiliğinden yenilenmez;** dışa aktarmadan önce `B`'ye basın.

## 7. DRC / ERC

**DRC** düğmesi paneli açar, **Denetle** tam denetimi koşar. Her satırda kural kodu, netler, ölçülen değer ve sınır yazar; **Git** ihlale yaklaşır.

Örnek: `DRC-CLR-TP — İz–pad boşluğu yetersiz · VCC ↔ FB · 0.075 mm (sınır 0.150 mm)`.

- **Düzeltmek için** izi seçin, `U` ile aynı bakırın tamamına genişletin, `Del` ile silin, yeniden çizin ve `B`'ye basın.
- **Kurallar & Net Sınıfları** sekmesinde sınırları üreticinize göre ayarlayın.
- **İstisna** bulguyu gerekçesiyle belgeye yazar; bulgu silinmez, *İstisnalar* sekmesinde görünür.
- **ERC** şemaya bakar. `ERC-UNCONN-PIN`, bağlanmamış pini ya da tek pinli neti bildirir.
- İndirilen bir kılıfın kendi çizimi de ihlal içerebilir (ör. pad'e fazla yakın serigrafi noktası). Bu gerçek bir bulgudur.

## 8. Kart simülasyonu

**Simülasyon** düğmesi sağda bir panel açar. Beş sekme vardır:

| Sekme | Verir |
|---|---|
| Düşüm | Besleme hattında gerilim düşümü, bakır kaybı, akım yoğunluğu |
| Isı | Kartın ve parçaların kararlı durum sıcaklığı |
| Güç ağacı | Kaynak, düzenleyici ve yüklerin gerilimi, akımı, kaybı, akım payı |
| SiPM | Isının, düşümün ve parazitlerin SiPM darbesine, gürültüsüne ve CTR'ye etkisi |
| Öneriler | Kart kopyasında denenip yeniden çözülmüş değişiklikler |

1. Girdileri yazın. Tek değer (`0.05`) veya aralık (`0.03..0.05`) olur. Alanlar boş gelir; eksik girdi adıyla bildirilir, program onun yerine sayı koymaz.
2. **Hesapla** düğmesine basın. **Harita** listesinden gerilim, akım yoğunluğu veya sıcaklığı seçin. İmlecin altındaki değer hem imlecin yanında hem renk ölçeğinde yazar.
3. **Önizleme** açıkken aynı harita gerçekçi 2B görünümde ve 3B kartta da görünür. 3B'de üst yüz F.Cu, alt yüz B.Cu'dur; parçalar yarı saydam çizilir.
4. Girdi veya kart değişince sonuç **ESKİDİ** olur. Yeniden hesaplayın ya da değişikliği geri alın.
5. Önerideki **Uygula** değişikliği tek adımda karta yazar. **Geri al** veya `Ctrl+Z` eski kartı birebir getirir.

Akım yoğunluğu ölçeği %99'luk dilimde biter, çünkü keskin iç köşedeki en büyük değer ağ inceldikçe büyür. Girdiler kartla birlikte kaydedilir (`simulation` alanı). SiPM sekmesi kristal, sensör ve ön yükselteç girdilerini üstteki **Akış** şeridinden alır.

> Sonuçlar hesaptır, **ölçümle doğrulanmadı**. Zamanlama modeli dört kör sınamada da kaldı; CTR değerleri küçük kristalde çoğunlukla iyimserdir. Pil ömrü girdisi panelde yoktur. Fizik denklemleri, uçtan uca SiPM + TIA kabul akışı, tam varsayım listesi ve sınırlar için bkz. [Kart Simülasyonu Kılavuzu](pcb-simulasyon.md).

## 9. Dedektör montajı (3B)

**Önizleme** içindeki **Montaj** düğmesi (tuş `4`) kristali, kuplajı, SiPM'i, kartı, kart parçalarını ve kutuyu aynı 3B sahnede gösterir. Her değişiklikten sonra denetim yeniden çalışır.

| Sekme | İş |
|---|---|
| Sonuç | Çarpışmalar, en dar boşluklar, optik hizalama, konnektör açıklığı, vida direkleri, ışık yolu. Satıra tıklayınca görünüm oraya gider. |
| Ölçüler | Konum, dönme ve ölçüler sayı yazılarak girilir. **Örnek montaj** bu kartın çevresine temsilî bir kutu, kristal ve SiPM koyar. **STL indir** kutuyu gövde, kapak veya tek parça olarak yazar. |
| Görünüm | Gövdeleri tek tek gizleme ve saydamlaştırma, patlatılmış görünüm, kesit düzlemi, iki nokta arası ölçme. |

- Çarpışan gövdeler kırmızıdır. `Ctrl+Z` / `Ctrl+Y` ölçü ve konum değişikliklerini geri alır / yineler. Kilitli parça önce **Kilidi aç** ile açılır.
- Temsilî ölçülü gövdeler taralı çizilir ve görünümün altında listelenir. Parça yüksekliği girilmediyse kılıftan tahmin edilir ve temsilî sayılır.
- Eksik ölçü adıyla bildirilir; program onun yerine sayı koymaz. Girdiler kartla birlikte kaydedilir (`assembly` alanı).
- STL ancak ağ kapalıysa verilir. Birim mm'dir.
- **Harita** listesinden seçilen sıcaklık, gerilim veya akım yoğunluğu bu görünümde de kartın üzerine çizilir; öteki gövdeler o sırada saydamlaşır.
- WebGL yoksa bir ileti çıkar; sonuç listesi ve ölçüler çalışmaya devam eder.

> İç içe geçme derinliği örneklenmiş bir **alt sınırdır**. Işık yolu denetimi yalnız doğrudan yolları arar; yansıma ve malzeme geçirgenliği hesaba katılmaz, sonuç "ışık sızdırmaz" anlamına gelmez. Kendi kutu STL'nizi arayüzden yükleme yoktur (sunucu kabul eder).

## 10. Dışa ve içe aktarma

**Dışa Aktar** önce DRC koşar. **DRC hatası varken ZIP, `.kicad_pcb`, CPL ve BOM düğmeleri kapalıdır;** ancak "DRC hatalarına rağmen yine de dışa aktar" kutusunu işaretlerseniz açılır. ERC hataları dışa aktarmayı durdurmaz.

| ZIP içindeki yol | İçerik |
|---|---|
| `gerber/*.g??` | Bakır, maske, pasta, serigrafi ve kart kenarı (RS-274X, mm) |
| `gerber/drill.drl` | Delikler (Excellon, metrik) |
| `assembly/CPL.csv`, `BOM.csv` | Dizgi konumları ve malzeme listesi |
| `kicad/` | `.kicad_pcb`, `.kicad_sch`, `.kicad_sym`, `.kicad_mod` |
| `drc_report.json` | Dışa aktarma anındaki DRC sonucu |
| `MANIFEST_SHA256.txt` | Her dosyanın SHA-256 özeti |

**İçe Aktar** KiCad dosyalarını açar. Desteklenmeyen öğe varsa atlananlar bir raporda listelenir; sessizce kaybolmaz.

## Kısayollar

Tuval odaktayken `?` tam listeyi açar.

| Tuş | İş | Tuş | İş |
|---|---|---|---|
| `A` | Bileşen bul | `S` / `P` / `H` | Seç / kaydır / net vurgula |
| `X` | Yol çiz | `V` | Via, katman değiştir |
| `Z` / `B` | Alan çiz / doldur | `D` / `E` | Diferansiyel çift / uzunluk |
| `M` / `G` | Taşı / izle birlikte sürükle | `R` / `F` / `L` | Döndür / çevir / kilitle |
| `U` | Seçimi bakır boyunca genişlet | `Del` | Sil |
| `+` / `−` | Etkin katman | `Home` | Kartı sığdır |
| `Ctrl+Z` / `Ctrl+Y` | Geri al / yinele | `Ctrl+S` / `Ctrl+O` | Kaydet / aç |
| `Ctrl+M` | Cetvel | `Alt+3` | [2B / 3B önizleme](pcb.md) |

## Sınırlar

- Otomatik yönlendirme bu editörde yoktur; yollar elle çizilir.
- Yay izler Gerber'e kısa doğru parçaları olarak yazılır (`G02`/`G03` yok).
- Dışa aktarılan dosyaların KiCad'in kendi programında açılması bu testte **ÖLÇÜLMEDİ**; test `.kicad_pcb` dosyasını bağımsız bir okuyucuyla denetler ve editörde yeniden açar.
- Gerçek üretim siparişi ve basılmış kart: **ÖLÇÜLMEDİ**.
