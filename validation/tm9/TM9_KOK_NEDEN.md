# TM.9 — KS.1 sonrası kök neden (POST-HOC)

Bu sonuçlar KS.1 ölçümleri bilindikten SONRA üretildi. Doğrulama sayılmaz; yeni bir kör sınama gerekir. Hiçbir girdi KS.1 ölçümüne uydurulmadı. Kaynak: Gundacker 2020, DOI 10.1088/1361-6560/ab63b4 (yalnız kristal parametreleri, KS.1 kilidinde). Üretim: `cargo run --release -p df-engine-lod0 --example tm9_ctr -- diag|ablate`.

## Madde 1 — P11 iki tepeli dağılım
- Kaynak: optik uç durum, kod hatası değil. 20 mm kristalde sekiz köşenin dördü (hava aralığı YOK) LCE 0,136-0,161; hava aralıklı beş durum 0,455-0,603. Çekilişler köşeleri eşit olasılıkla seçtiği için dağılım iki tepeli. Hava aralıksız durumda CTR 488-573 ps, aralıklıda 87-97 ps (`diag_p11_tm9.json`).
- Foton sayısı: elenen yok (6000/6000 olay damgalı, ~1600 fotoelektron), `step_limit_lost` = 0. Elendi.
- Eşik taraması: GERÇEK kusur. Hava aralıksız durumlarda en iyi eşik kilitli taramanın alt ucunda (0,5 spe); 0,1 spe eklenince 606→573 ve 520→488 ps (yüzde 5-6). İki bozuk nokta eklemek ortancayı belirlemez; ortanca hâlâ iki dalın karışımı.
- Hava aralıksız dal 3 mm kristalde zararsız (LCE 0,59-0,65), 20 mm de uzak uçtan sönüm 0,018 ile yakın uç 0,59 arası. Bu dalın fiziksel olup olmadığını bağımsız kaynakla belirleyemedim: **ÖLÇÜLMEDİ/KAYNAKSIZ**. Dalı ölçüme bakarak seçmek yasak, seçilmedi.

## Madde 2 — Elektronik gürültü
YAPILAMADI: yayımlanmış SiPM/yükselteç gürültü ve eğim değeri okunamadı (indirme ve arama izni yok, SORULAR S-TM9-1). Kaynaksız değer kullanılmadı; `noise_rms_mv` = 0 kaldı. Etkisi **ÖLÇÜLMEDİ**.

## Madde 3 — Modelde var mı
| Etki | Durum |
|---|---|
| Lider kenarda foton sayısı dalgalanması | VAR: olay başına Poisson(E·LY·LCE·PDE); eşik mutlak olduğundan zaman yürümesini doğal üretir |
| Zaman yürümesi | VAR (mutlak eşik, düzeltme yok) |
| Enerji penceresi | YOK: tüm olaylar tek 511 keV birikimi, fotopik seçimi ve Compton olayları yok. Etkisi ÖLÇÜLMEDİ |

## Madde 4 — İki bileşenli bozunma (kütüphane: `ArrivalMix::with_decay`, `run_timing_mix_scan`, testli)
Merkez girdilerle en iyi eşikli CTR [ps], tek etkin sabit (taban) ve iki bileşen:
| Nokta | Taban | İki bileşen | Fark % |
|---|---|---|---|
| P1 | 60 | 60 | -0,3 |
| P2 | 58 | 58 | 0,0 |
| P3 | 68 | 68 | -0,4 |
| P4 | 53 | 53 | -0,7 |
| P5 | 61 | 60 | -0,7 |
| P6 | 54 | 53 | -0,7 |
| P7 | 48 | 48 | -0,5 |
| P8 | 48 | 48 | -0,5 |
| P9 | 61 | 59 | -2,5 |
| P10 | 46 | 46 | -0,5 |
| P11 | 97 | 97 | +0,9 |
Sonuç: iki bileşenli bozunma farkı en çok yüzde 2,5, KS.1 açığının (yüzde 12-24) nedeni DEĞİL. Açığı açıklayan kalan aday elektronik gürültü ve SiPM etkin alanı; her ikisi ÖLÇÜLMEDİ.

## Düzeltme notu (GD.TM.9 çapraz inceleme, POST-HOC)
- `ablate_tm9.json` eski biçiminde `noise` = `base` ve `both` = `two_decay` idi: koşu gürültü 0 ile yapılmıştı (Madde 2), kayıt bunu söylemiyordu. Bu sütunlar "gürültü etkisi sıfır" demek DEĞİLDİ. Kayıt yeniden üretildi: gürültü verilmeyince iki koşul koşulmaz, `null` ve `noise_status: NOT_RUN` yazılır. Kaynaklı gürültüyle koşu: `validation/tm10/ablate_noise.json`.
- `ablate` artık yalnız kilitli eşik taramasını (0,5 spe'den başlar) kullanır; 0,1 ve 0,25 spe yalnız `diag` kipinde. 11 noktanın `base` ve `two_decay` değerleri bit düzeyinde aynı kaldı (en iyi eşikler 1,5-6 spe), Madde 4 tablosu geçerli.
- Kazanç: eşik ve gürültü tek SPAD genliğine oranlı olduğundan sonuçtan düşer (testli). Sensör yükselme süresi düşmez: gürültü etkisi (oran 0,030769) TM.4 kilidindeki aralığın uçlarında koşuldu (`tm9_ctr rise 0.030769`, `noise_rise_sensitivity.json`). En büyük artış: 0,1 ns'de +0,08 ps, 0,2 ns'de +0,12 ps, 0,5 ns'de +0,32 ps (P8, %0,7). Nokta bazlı SiPM yükselme süresi ve kazancı kilitte yok: **ÖLÇÜLMEDİ**.
