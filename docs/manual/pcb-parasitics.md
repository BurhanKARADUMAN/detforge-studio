# PCB Parazitik Çıkarma ve TIA Darbe Şekli Etkisi (`df-pcb::parasitics`)

## Amaç

Yönlendirilmiş bir baskı devre kartından (`Board` + `Placement` + `RoutedBoard`) iz, via, pad ve izler arası kuplaj parazitiklerini (`R_dc`, `R_ac`, `L`, `C`, `Z_0`, `t_pd`, `I_max`) çıkarır; bunları `df-spice-bridge` / `df-pcb` SPICE deck'ine toplu `π` / `T` / çok-bölümlü `π` RLC ağları olarak geri besler (`back_annotate_spice_deck`) ve yerleşik L-kararlı TR-BDF2 MNA çözücüsüyle TIA darbe şekline etkisini (`simulate_tia_pulse_impact`) raporlar.

## Kullanılan Fiziksel Modeller

- **İz direnci:** `R_dc = ρ(T) l / (w t)` (`α_Cu = 0.00393 K⁻¹`, 20 °C referans); yüksek frekans deri etkisi `δ = 1 / sqrt(π f μ_0 σ)` üzerinden `R_ac(f)`.
- **Mikroşerit:** Hammerstad–Jensen (1980) kapalı formülü (sonlu bakır kalınlığı düzeltmeli); `sqrt(L'/C') = Z_0` ve `sqrt(L'C') = sqrt(ε_eff)/c_0` özdeşlikleri tam sağlanır.
- **Şerit hat (stripline):** Cohn–Wadell konformal haritalama (geniş ve dar şerit rejimleri).
- **Via parazitikleri:** İçi boş silindir DC direnci, Johnson–Graham / Goldfarb–Pucel endüktansı `L = (μ_0 h / 2π)(ln(4h/d) + 1)` ve koaksiyel varil-antipad kapasitansı `C = 2π ε_0 ε_r h / ln(D_anti / D_pad)`.
- **Akım taşıma (ampacity):** IPC-2152/IPC-2221 muhafazakâr güç yasası (`k = 0.048` dış, `0.024` iç katman).
- **TIA geçici çözümü:** Bi-eksponansiyel dedektör akımı (`τ_r`, `τ_f`, `Q`) + eviren TIA (`R_f`, `C_f`, sonlu `A_0`, isteğe bağlı `GBW`) üzerinde TR-BDF2 MNA zaman integrasyonu.

## Çalışan Örnek

```bash
cargo run -p df-pcb --example tia_parasitics
cargo test -p df-pcb --test parasitics
```

Örnek, LYSO SiPM + Hızlı TIA taşıyıcı kartını 2 katmanlı (1.6 mm FR-4) ve 4 katmanlı (`0.20 mm` prepreg + `In1.GND`) yığınlarda karşılaştırır, Türkçe Markdown raporunu yazar ve `circuit.tia_fast_ideal` SPICE deck'ine parazitikleri geri besler.

## Dedektörden Karta Zincir (`POST /api/chain/v1`)

Kristal, SiPM, bağlama ve ön yükselteç seçimini, isteğe bağlı bir `detforge.pcb/v2` belgesinin giriş netiyle birleştirir; tek hücre darbesi, yükselme süresi, gürültü ve CTR döndürür. Her sonuç birimini, kaynağını ve motorunu taşır.

- **Kart modeli:** `L C y'' + R C y' + y = x`. `C`, SiPM uç kapasitansı ile net kapasitansının yarısıdır.
- **Kart yokken** sonuç mevcut motorlarınkiyle aynıdır.
- **Zamanlama** kartı yalnız eşdeğer yükselme süresiyle görür. KS.1, KS.4, KS.6 ve KS.9 kör sınamaları **FAIL**; küçük kristalde CTR çoğunlukla olduğundan iyi çıkar, KS.9'da 20 mm kristalde olduğundan kötü çıktı.
- **Yükselme süresi endüktansla tekdüze artmaz:** küçük `L` çınlamayla kenarı dikleştirir ve süreyi kısaltır, büyük `L` uzatır. Kısalan bölge zamanlama kazancı değildir: yanıt bir not taşır, PCB sekmesindeki yerleşim önerileri de kendi kartları için uyarı gösterir.
- **Zamanlama belirsizliği:** `ctr_leading_edge_fwhm` ve `ctr_cfd_fwhm`, `df-engine-lod0 (6_timing)` (`timing::spread`) tarafından yinelemeli 5σ kırpılmış örnek standart sapmasından `√2 · 2,3548 · σ` Gauss ölçeklemesiyle hesaplanır (histogram yarı yüksekliği değildir). `ctr_leading_edge_stat_sigma` ve `ctr_cfd_stat_sigma`, bu 5σ kırpılmış zaman damgaları üzerinde dağılımdan bağımsız (leave-one-out jackknife) 1σ MC sayım istatistiksel belirsizliğini verir; çarpık/kuyruklu dağılımlardaki basıklığı (kurtosis) içerir, sistematik model sapması hariçtir ve kör sınama uyarısında ayrıca belirtilir.
- **Arayüz akış şeridi (ZN.2):** mevcut 22 sekmeyi çoğaltmadan sekme çubuğunun altında 4 adımlı bir şerit sunar: **Dedektör → Ön yükselteç → Kart → Sonuç**. Her adımda girdinin nereden geldiği (aktif proje, katalog veya önceki adım) görünür. Kart adımında PCB editöründe bir iz değiştirildiğinde (ör. Özellikler panelinden genişlik düzenlenince) Sonuç adımı **Eskidi** işareti alır ve tek tıkla yenilenir. Sonuç adımında kartsız ve kartlı zamanlama yan yana, farkı ve istatistiksel belirsizliğiyle listelenir; kapatılamayan kör sınama uyarısı sonucun yanında durur.
- Kartın gürültüye etkisi: **ÖLÇÜLMEDİ**.

## Sınırlar ve Bilinen Kısıtlar

- **Yarı-TEM toplu eleman sınırı:** İz uzunluğu dalga boyunun ~1/10'unu (`l > λ/10`) aştığında tek `π` modeli faz/yansıma detaylarını yakalamaz; `LumpedModelKind::MultiSectionPi { sections }` (en fazla 8 bölüm) kullanılmalıdır.
- **Dönüş yolu varsayımı:** Mikroşerit/şerit hat formülleri kesintisiz referans düzlemi varsayar; yarık düzlem (split plane) üzerindeki dönüş yolu indüktans artışı modellenmez.
- **3B alan çözücü değildir:** Köşe süreksizlikleri, yakın 3B geometri etkileşimleri ve tam dalga ışıma (FEM/MoM) hesaplanmaz.
- **Dış SPICE çapraz doğrulaması:** `ngspice` / `LTspice` koşusu isteğe bağlıdır; çalıştırılmadığında raporda açıkça **ÖLÇÜLMEDİ** olarak gösterilir.
