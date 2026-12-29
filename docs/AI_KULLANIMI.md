# Yapay zekâ kullanımı beyanı

Bu belge DetForge Studio'nun geliştirilmesinde üretken yapay zekânın nasıl kullanıldığını şeffaf biçimde
açıklar. Makale ve yazılım yayınlarında (JOSS, JINST/IEEE TNS) atıf yapılacak kayıt budur. Yalnız
proje sahibinin bilebileceği ve henüz yazılmamış yerler açıkça belirtilmiştir.

## Kullanılan araç

| araç | sağlayıcı | kullanım |
|---|---|---|
| Claude Code (komut satırı ajanı), modeller Claude Opus 5.5 ve 5.6 | Anthropic | Kod, test ve belge yazımı; derleme/test/ölçüm komutlarını çalıştırma |
| Google Antigravity (ajan), Gemini modelleri | Google | Kod ve test yazımı; Claude ajanlarının işini çapraz inceleme |
| Claude (sohbet) | Anthropic | Görevlerin planlanması, dalların birleştirilmesi, sürüm hazırlığı, README ve tanıtım videosu |

## Nasıl kullanıldı

- **Çalışma düzeni:** Ajanlar ayrı geliştirme dallarında yerel commit'ler üretir; `main`'e birleştirme,
  etiketleme ve `git push` işlemleri yalnızca proje sahibi tarafından yapılır.
- **İş tanımı:** Kapsam, kilometre taşları ve kabul ölçütleri proje sahibi tarafından belirlenir; tasarım
  seçenekleri gerektiğinde proje sahibine sorulur (ör. analiz motorunda Python ortamı, veri biçimi, lisans ve
  yazar listesi). Doğrulama ölçütleri çalıştırma öncesinde `validation/PRE_REGISTERED_CRITERIA.md` ve
  `validation/benchmarks/<id>/benchmark.json` dosyalarında kilitlenir.
- **Kapsam:** Bu açık kaynak depo ilk halka açık sürümde (`v1.0.0`) temiz tek commit ile başlatıldığı için
  ve `v1.1.0` de tek commit olarak yayımlandığı için ajan katkısı halka açık commit geçmişinden okunamaz.
  `v1.0.3` ile `v1.1.0` arasındaki kodun büyük bölümünü yapay zekâ ajanları yazdı.
- **Belgeler:** `docs/manual/`, `docs/VALIDATION.md`, `docs/REPORT_2026-12.md` ve bu belge yapay zekâ
  araçlarının yardımıyla taslak hâlinde yazıldı.

## İnsan doğrulaması ve otomatik denetimler

- **Otomatik:** Her adımda `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace` (`789` geçen, `0` hata, `84` atlanan; 2026-12-22), `tools/check_ui_syntax.py` ve
  `tools/playwright_smoke.py` temiz olmak zorundadır (CI: `.github/workflows/ci.yml`). Fizik modelleri analitik
  beklentilere (moment testleri, Klein–Nishina, Borel–Tanner, doluluk istatistiği), Geant4 11.2.2
  referanslarına ve açık deneysel ölçüm verilerine (`validation/`) karşı test edilir.
- **Holdout:** Geant4 holdout noktaları (`validation/g4_lyso_holdout.csv`) ve ayrılmış ölçüm setleri hiçbir
  ayarlamada kullanılmaz; yalnızca değerlendirmede açılır.
- **Sayılar:** Belgelerde verilen sayısal sonuçlar ajanın tahmini değil, çalıştırılan kodun çıktısıdır;
  doğrulama özeti `python validation/run_all.py` ile tek komutla yeniden üretilebilir
  (`validation/results/run_all_summary.json`).
- **Kaynaklar:** Belgelere yalnızca varlığı ve DOI/URL bilgisi doğrulanan kaynaklar girer; erişilemeyen veri
  setleri (`ERİŞİLEMEDİ`) açıkça bildirilir, sentetik veriyle ikame edilmez.
- **Fizik varsayımları:** Her varsayım, post-hoc düzeltme ve başarısız test (`FAIL`) `docs/VALIDATION.md`
  içinde ayrı ayrı listelenir; böylece proje sahibi ve hakemler tek tek denetleyebilir.
- **Proje sahibinin incelemesi:** Geliştirme dallarının `main`'e birleştirilmesi proje sahibi tarafından
  yapılır. İnceleme derinliği ve elle doğrulanan kısımlar bu belgeye henüz yazılmadı.

## Bilinen riskler

- Yapay zekâ akla yatkın ama yanlış fizik varsayımları ya da uydurma kaynaklar üretebilir. Önlemler yukarıdadır;
  doğrulanmamış hiçbir varsayım "doğrulanmış" olarak sunulmaz.
- Ajan veri üretmez: referans veriler Geant4 çalıştırmalarından (`validation/`) ve açık veri setlerinden
  (DOI, lisans ve SHA-256 kaydıyla; `scripts/fetch_*.py`) gelir.
