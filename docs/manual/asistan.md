# Yerel Asistan

## Amaç
**Asistan** sekmesi, DetForge Studio belgelerini (`docs/manual/*.md`), galeri örneklerini (`examples/`) ve bileşen kataloğunu (`library/`) tamamen yerel olarak indeksler; belgeye dayalı soru-cevap ve kural tabanlı **Rehberli Başlangıç** önerileri sunar.

## Gizlilik (Bilgisayardan Veri Çıkmaz)
- Arama indeksi (Okapi BM25, `df-catalog::knowledge`) tümüyle yerel dosya sisteminde ve bellekte çalışır.
- İsteğe bağlı yerel LLM bağlantısı (`df-catalog::assistant`) **yalnızca geri döngü (`127.0.0.1`, `localhost`, `::1`)** üzerindeki Ollama örneğine bağlanır (`http://127.0.0.1:11434`, varsayılan model `qwen2.5:7b`). Harici alan adları veya uzak IP adresleri sunucu tarafından reddedilir; dış ağa hiçbir veri gönderilmez.

## Özellikler ve Örnekler
1. **Yerel Belge Sohbeti (`POST /api/assistant-ask`):**
   - Örnek soru: *"SiPM satürasyonu veya bias_mismatch eşiği nedir?"*
   - Önce BM25 ile en ilgili belgeler bulunur ve `source_file` + `section` + alıntı döndürülür.
   - Ollama erişilemiyorsa veya kapalıysa açık bir durum mesajıyla kural tabanlı belge alıntı özetine düşer.
   - **Uydurma önleme:** Eşleşen belge yoksa LLM'e tahminde bulunma şansı vermeden doğrudan *"Belgede yok"* yanıtı döner.
2. **Rehberli Başlangıç Sihirbazı (`POST /api/assistant-guide`):**
   - Ne ölçüleceği, kristal (`LYSO:Ce`, `EJ-200`, `NaI(Tl)`), sensör (`SiPM`, `PMT`) ve elektronik seçilir.
   - Uygun galeri örneğini (`lyso_sipm_tia`, `muon_telescope` veya engelli `nai_cs137` için `BLOCKED` nedeni) ve hedef sekmeyi önerir.
   - Ollama kapalıyken de eksiksiz çalışır; öneri **yalnızca kullanıcı `Uygula` düğmesine tıkladığında** etkin projeye/sekmeye uygulanır.

## Bilinen Sınırlar
- Yanıtlar yalnızca mevcut depo belgelerine dayanır; henüz modellenmemiş fizik veya doğrulanmamış veri setleri için *"Belgede yok"* veya *"ENGELLİ"* uyarısı gösterilir.
- Yerel LLM yanıt kalitesi kullanıcının `127.0.0.1:11434` altında çalıştırdığı Ollama modeline bağlıdır; LLM olmadan da arama + rehberli sihirbaz tam çalışır.
