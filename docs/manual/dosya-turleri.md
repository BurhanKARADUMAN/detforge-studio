# Desteklenen dosya türleri

Tablo `GET /api/file-types` (kaynak: `crates/df-server/src/filetypes.rs`) ile aynıdır; UI'de **Dosyalar**
düğümünde de gösterilir. Her türün örnek dosyası vardır ve `cargo test -p df-server file_types` her
örneği gerçek içe aktarıcıdan geçirir. Örnek verilerin başlığı "SYNTHETIC EXAMPLE" ise ölçüm değildir.

## Desteklenenler

| Tür | Uzantı | Nerede kullanılır | Örnek dosya | Not |
|---|---|---|---|---|
| DetForge projesi | `.dfproj.json` | Dosyalar düğümü / proje seçici | `examples/lyso_sipm_tia.dfproj.json` | Şemaya uymayan JSON proje sayılmaz. |
| Spektrum CSV | `.csv .tsv .txt .dat` | Kullanıcı ölçümü karşılaştırma | `examples/user_measurement/synthetic_cs137.csv` | İlk sütun enerji veya kanal, ikinci sütun sayım; başlık satırı gerekir. |
| NPES JSON (v2) | `.json` | Kullanıcı ölçümü karşılaştırma, NPES içe aktarma | `examples/file_types/npes_minimal.json` | Yalnız NPESv2; ilk enerji spektrumu okunur. |
| Amptek PMCA .mca | `.mca` | Kullanıcı ölçümü karşılaştırma | `examples/user_measurement/synthetic_cs137.mca` | `<<PMCA SPECTRUM>>` … `<<DATA>>` … `<<END>>` metin biçimi. |
| Excel çalışma kitabı | `.xlsx` | Kalibrasyon içe aktarma | `examples/file_types/spectrum.xlsx` | İlk sayfa, ilk satır başlık. Eski `.xls` desteklenmez. |
| Osiloskop / DAQ CSV | `.csv` | Donanım köprüsü | `examples/file_types/scope_waveform.csv` | `t_ns, ch1_mv[, ch2_mv]`; en az 4 sayısal satır; saniye girişi ns'ye çevrilir. |
| SPICE deck / alt devre | `.lib .cir .sub .mod .sp` | Elektronik düğümü | `library/circuits/tia_fast_ideal/spice/tia_fast.cir` | En az bir `.subckt` gerekir. |
| STL (CAD ağı) | `.stl` | Geometri düğümü, 3B sekmesi | `examples/cad/hex_lyso_prism.stl` | ASCII veya ikili; birim mm. |
| COMSOL alan tablosu | `.txt .csv` | Alan sekmesi | `examples/fields/si_pin_300um_comsol.txt` | x, y, potansiyel ızgarası. |

## Desteklenmeyenler

| Tür | Uzantı | Örnek (reddedilir) | Ne yapmalı |
|---|---|---|---|
| KiCad ayak izi (.kicad_mod) | `.kicad_mod` | `examples/file_types/unsupported/example.kicad_mod` | PCB ayak izi okunmaz; boyutları geometri düğümüne elle girin. |
| GDML geometri | `.gdml` | `examples/file_types/unsupported/example.gdml` | Geometriyi STL olarak dışa aktarıp yükleyin. |

Ayrıca `.step .stp .iges .igs .dwg .dxf .xls` ve çalıştırılabilir dosyalar (`.exe .dll .bat .cmd .ps1 .msi`)
yüklemede reddedilir.

## Hata davranışı

- Desteklenmeyen dosya yüklenince sunucu HTTP 400 ve şu biçimde bir mesaj döner; dosya çalışma alanına **yazılmaz**:
  `Desteklenmeyen dosya türü: 'x.gdml' (GDML geometri). … Desteklenenler: <liste>.`
- `.json` dosyası ne proje ne NPESv2 ise aynı şekilde reddedilir.
- Ölçüm karşılaştırmada bilinmeyen uzantı: `unsupported file type '.x' — Desteklenmeyen dosya türü. Desteklenenler: …`.
- Bozuk içerik (ör. başlıksız CSV, `.subckt` içermeyen SPICE) ilgili içe aktarıcının hata mesajıyla bildirilir; panik yoktur.

## Sınırlar

- Binary HDF5 (`.h5`) yalnız WSL analiz ortamında okunur; yükleme yolunda desteklenmez (**ÖLÇÜLMEDİ**: örnek dosya yok).
- Dosya içeriği türü uzantıdan çıkarılır; uzantısı yanlış verilmiş dosya ilgili içe aktarıcının hatasını alır.
