//! DATA.4 entegrasyon testleri: `df-spectro` pik bulma + Bayesian izotop
//! tanıma motoru, OpenGammaProject/Gamma-Spectrum-Database (GPL-3.0, pinned
//! commit 60d3382af94f3db69775de0f7795dbd21386c768) gerçek referans
//! spektrumları üzerinde doğrulanır.
//!
//! Veri yolu `CARGO_MANIFEST_DIR/../..` üzerinden çözülür (repo kökü):
//! `calibration/datasets/zenodo_csitl_sipm_23580810/opengamma_csv/` altındaki
//! `energy_kev,counts` CSV'leri; ham HTML'ler `raw/opengamma/` içindedir ve
//! SHA-256'ları `dataset.json`'da kayıtlıdır.

use std::fs;
use std::path::PathBuf;

use df_spectro::*;

fn dataset_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("calibration/datasets/zenodo_csitl_sipm_23580810")
}

/// OpenGamma CSV'sini okur: `(enerji_kev, sayım)` çiftleri, kanal sırasıyla.
fn read_spectrum(name: &str) -> Vec<(f64, f64)> {
    let path = dataset_dir()
        .join("opengamma_csv")
        .join(format!("{name}.csv"));
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("açık veri seti CSV'si okunamadı {}: {e}", path.display()));
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if i == 0 {
            continue; // başlık: energy_kev,counts
        }
        let mut it = line.split(',');
        let e: f64 = it
            .next()
            .unwrap_or_else(|| panic!("{name}: satır {i} enerjisi yok"))
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("{name}: satır {i} enerji: {e}"));
        let c: f64 = it
            .next()
            .unwrap_or_else(|| panic!("{name}: satır {i} sayımı yok"))
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("{name}: satır {i} sayım: {e}"));
        out.push((e, c));
    }
    assert!(!out.is_empty(), "{name}: boş spektrum");
    out
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn dataset_manifest_sha256_matches_extracted_csvs() {
    let text =
        fs::read_to_string(dataset_dir().join("dataset.json")).expect("dataset.json okunamadı");
    // Bağımlılık eklemeden minimal tarama: dataset.json'daki dosya girdileri
    // {name, source_url, size_bytes, sha256, license} biçimindedir.
    // "name": "opengamma/<Isotope>.html" girdisinden sonra gelen ilk
    // "sha256" o dosyanindir; ham HTML'in SHA-256'sı raw/opengamma/ altındaki
    // dosyayla doğrulanır, ardından CSV sayısı 36'ya eşitlik kontrolü yapılır.
    let mut pending: Option<String> = None;
    let mut checked = 0usize;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("\"name\":") {
            let n = rest.trim().trim_matches(',').trim_matches('"');
            if let Some(stem) = n
                .strip_prefix("opengamma/")
                .unwrap_or(n)
                .strip_suffix(".html")
            {
                pending = Some(stem.to_string());
            }
        } else if let Some(rest) = t.strip_prefix("\"sha256\":") {
            let Some(stem) = pending.take() else { continue };
            let s = rest.trim().trim_matches(',').trim_matches('"');
            let raw = dataset_dir()
                .join("raw/opengamma")
                .join(format!("{stem}.html"));
            let content = fs::read(&raw).unwrap_or_else(|e| panic!("{stem}.html: {e}"));
            assert_eq!(
                df_core::sha256_bytes(&content),
                s,
                "{stem}.html SHA-256 dataset.json ile eşleşmiyor"
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 36, "dataset.json dosya sayısı: {checked}");
    // Türetilmiş CSV manifest'i de tutarlı olmalı: her CSV girdisindeki
    // csv_sha256, opengamma_csv/<name>.csv dosyasının gerçek özeti olmalı.
    let man_text = fs::read_to_string(dataset_dir().join("opengamma_csv/manifest.json"))
        .expect("manifest.json okunamadı");
    let mut name: Option<String> = None;
    let mut man_checked = 0usize;
    for line in man_text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("\"name\":") {
            name = Some(rest.trim().trim_matches(',').trim_matches('"').to_string());
        } else if let Some(rest) = t.strip_prefix("\"csv_sha256\":") {
            let Some(n) = name.take() else { continue };
            let s = rest.trim().trim_matches(',').trim_matches('"');
            let csv = dataset_dir().join("opengamma_csv").join(format!("{n}.csv"));
            let content = fs::read(&csv).unwrap_or_else(|e| panic!("{n}.csv: {e}"));
            assert_eq!(
                df_core::sha256_bytes(&content),
                s,
                "{n}.csv manifest SHA-256 eşleşmiyor"
            );
            man_checked += 1;
        }
    }
    assert_eq!(man_checked, 36, "manifest CSV sayısı: {man_checked}");
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn peak_finding_recovers_cs137_661_in_real_opengamma_spectrum() {
    let spec = read_spectrum("Cs-137");
    let counts: Vec<f64> = spec.iter().map(|&(_, c)| c).collect();
    // Gerçek OpenGamma Cs-137 örneği: 661.66 keV'de baskın fotopik.
    let peaks = find_peaks(&counts, 8, 16, 50.0);
    assert!(!peaks.is_empty(), "pik bulunamadı");
    // Enerji ekseni CSV'de saklanır; pik indeksi →enerji eşlemesi için
    // x ekseni dosyadan ayrıca okunur (aynı satır sırası).
    let energies: Vec<f64> = spec.iter().map(|&(e, _)| e).collect();
    let best = peaks
        .iter()
        .max_by(|a, b| a.height.total_cmp(&b.height))
        .unwrap();
    let e_best = energies[best.index];
    assert!(
        (e_best - 661.657).abs() < 5.0,
        "en baskın pik 661.66 keV olmalı, bulunandı: {e_best:.3} keV"
    );
    assert!(best.prominence > 1000.0, "pik çıkıntışi çok düşük");
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn peak_finding_recovers_reference_spectra_with_real_content() {
    // OpenGamma repo'sunda bazı dosyalar placeholder paylaşsa da Cs-137 ve Bi-207
    // gerçek ölçüm spektrumlarıdır. Bi-207 örneğinde Pb K-alpha X-ışını
    // (~74.8 keV) ve 569.70 / 1063.66 keV ana gamma fotopikleri bulunmalıdır.
    let spec = read_spectrum("Bi-207");
    let counts: Vec<f64> = spec.iter().map(|&(_, c)| c).collect();
    let energies: Vec<f64> = spec.iter().map(|&(e, _)| e).collect();
    let peaks = find_peaks(&counts, 8, 16, 200.0);
    assert!(!peaks.is_empty(), "Bi-207: pik bulunamadı");
    let found_energies: Vec<f64> = peaks.iter().map(|p| energies[p.index]).collect();
    for target in [74.8, 569.7, 1063.7] {
        assert!(
            found_energies.iter().any(|&e| (e - target).abs() < 5.0),
            "Bi-207 {target} keV piki bulunamadı: {found_energies:?}"
        );
    }
}

#[test]
fn bayes_identification_on_real_cs137_peak() {
    // Gerçek OpenGamma Cs-137 örneğinin baskın çizgisi (661.66 keV) ile
    // Bayesian tanıma Cs-137'yi baskın çıkarmalı.
    let peaks = vec![ObservedPeak {
        energy_kev: 661.657,
        area: 6382.0, // gerçek OpenGamma Cs-137 örneğinin tepe sayımı
    }];
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "Cs-137");
    assert!(ids[0].posterior > 0.5);
    assert!(!false_alarm(&ids, 0.5));
}

#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn extracted_spectra_have_expected_shape() {
    let names = [
        "Cs-137", "Co-60", "K-40", "Am-241", "Ba-133", "Na-22", "Ra-226",
    ];
    for name in names {
        let spec = read_spectrum(name);
        assert_eq!(spec.len(), 8192, "{name}: beklenmeyen kanal sayısı");
        assert!(
            spec.iter().all(|&(_, c)| c.is_finite() && c >= 0.0),
            "{name}: negatif/sonsuz sayım"
        );
    }
}
