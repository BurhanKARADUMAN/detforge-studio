//! ön-kayıtlı benchmark `z_spectro_nuclide_id` entegrasyon testi.
//!
//! Ölçütler `validation/benchmarks/z_spectro_nuclide_id/benchmark.json`'dan
//! okunur (gevşetilemez); girdiler örnek
//! `crates/df-spectro/examples/n42_nuclide_id.rs` ile birebir aynıdır ve
//! deterministiktir (df_core::Rng, seed tabanı 20261213).

use df_core::Rng;
use df_spectro::*;

const SEED_BASE: u64 = 20261213;
const Z1_ISO: [&str; 6] = ["Cs-137", "Co-60", "Am-241", "K-40", "Ba-133", "Na-22"];
const Z1_TRIALS: usize = 40;
const Z1_TOTAL_PEAK_COUNTS: f64 = 4.0e3;
const Z1_BACKGROUND_COUNTS: f64 = 4.0e3;

fn benchmark_doc() -> serde_json::Value {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let path = format!("{root}/validation/benchmarks/z_spectro_nuclide_id/benchmark.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("okunamadı {path}: {e}"));
    serde_json::from_str(&text).expect("benchmark.json geçerli JSON olmalı")
}

/// z1: düşük sayım / yüksek arka planda top-1 izotop tanıma hassasiyeti ve
/// yanlış pozitif oranı (güvenli yanlış çağrı: posterior >= 0.5).
#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn z1_low_count_nuclide_id_meets_criteria() {
    let doc = benchmark_doc();
    let acc = &doc["acceptance"];
    let sens_min = acc["z1_sensitivity_min"]
        .as_f64()
        .expect("z1_sensitivity_min");
    let fpr_max = acc["z1_false_positive_rate_max"]
        .as_f64()
        .expect("z1_fpr_max");
    assert!(
        sens_min >= 0.95 && fpr_max <= 0.02,
        "ölçütler gevşetilmiş olamaz"
    );

    let mut correct = 0usize;
    let mut false_positives = 0usize;
    for (ii, name) in Z1_ISO.iter().enumerate() {
        let spec = find_isotope(name).expect("kütüphane izotopu");
        for trial in 0..Z1_TRIALS {
            let mut rng = Rng::new(SEED_BASE + ii as u64 * 1000 + trial as u64);
            let cfg = SynthConfig {
                n_channels: 2048,
                kev_per_channel: 0.73,
                e_offset: 0.0,
                fwhm_a: 4.0,
                fwhm_b: 0.0035,
                total_peak_counts: Z1_TOTAL_PEAK_COUNTS,
                compton_source: None,
                compton_counts: 0.0,
                background_counts: Z1_BACKGROUND_COUNTS,
            };
            let spectrum = synth_spectrum(&cfg, spec.lines, &mut rng);
            let peaks = find_peaks(&spectrum, 15, 20, 10.0);
            let observed: Vec<ObservedPeak> = peaks
                .iter()
                .map(|p| {
                    let energy = p.index as f64 * cfg.kev_per_channel;
                    let sigma_ch = (cfg.fwhm_a + cfg.fwhm_b * energy).sqrt()
                        / 2.354_820_045_030_949_3
                        / cfg.kev_per_channel;
                    ObservedPeak {
                        energy_kev: energy,
                        area: p.height * sigma_ch * (2.0 * std::f64::consts::PI).sqrt(),
                    }
                })
                .collect();
            let idents = identify(&observed, &IdentifyOptions::default());
            match idents.first() {
                Some(t) if t.name == *name => correct += 1,
                Some(t) if t.posterior >= 0.5 => false_positives += 1,
                _ => {}
            }
        }
    }
    let n = (Z1_ISO.len() * Z1_TRIALS) as f64;
    let sensitivity = correct as f64 / n;
    let fpr = false_positives as f64 / n;
    assert!(
        sensitivity >= sens_min,
        "z1 hassasiyet {sensitivity:.4} < {sens_min}"
    );
    assert!(fpr <= fpr_max, "z1 yanlış pozitif {fpr:.4} > {fpr_max}");
}

/// z2: çakışan pik (Co-60 + Cs-137) alanlarının fit doğruluğu <= %3.
#[test]
#[ignore = "requires local validation/calibration datasets excluded from public release"]
fn z2_overlapping_peak_area_accuracy() {
    let doc = benchmark_doc();
    let max_err = doc["acceptance"]["z2_peak_area_max_rel_err_max"]
        .as_f64()
        .expect("z2 ölçütü");
    assert!(max_err <= 0.03, "ölçüt gevşetilmiş olamaz");

    let mut rng = Rng::new(SEED_BASE + 7);
    let cfg = SynthConfig {
        n_channels: 2048,
        kev_per_channel: 0.73,
        e_offset: 0.0,
        fwhm_a: 4.0,
        fwhm_b: 0.0035,
        total_peak_counts: 4.0e5,
        compton_source: None,
        compton_counts: 0.0,
        background_counts: 5.0e3,
    };
    let mut lines: Vec<LineSpec> = Vec::new();
    lines.extend_from_slice(&CO60_LINES);
    lines.extend_from_slice(&CS137_LINES);
    lines.extend_from_slice(&EU152_LINES);
    let spectrum = synth_spectrum(&cfg, &lines, &mut rng);

    let peaks = find_peaks(&spectrum, 6, 30, 300.0);
    let mut inits: Vec<HypermetPeak> = Vec::new();
    for expected_energy in [661.657_f64, 1173.228, 1332.492] {
        let expected_ch = expected_energy / cfg.kev_per_channel;
        let cand = peaks
            .iter()
            .min_by(|a, b| {
                (a.index as f64 - expected_ch)
                    .abs()
                    .total_cmp(&(b.index as f64 - expected_ch).abs())
            })
            .unwrap_or_else(|| panic!("{expected_energy} keV pik bulunamadı"));
        let sigma = ((cfg.fwhm_a + cfg.fwhm_b * expected_energy).sqrt()
            / (2.35482 * cfg.kev_per_channel))
            .max(1.0);
        let amp = cand.height * sigma * (2.0 * std::f64::consts::PI).sqrt();
        inits.push(HypermetPeak::symmetric(amp, cand.index as f64, sigma));
    }
    let bg0 = spectrum.iter().copied().fold(f64::INFINITY, f64::min);
    let x: Vec<f64> = (0..cfg.n_channels).map(|i| i as f64).collect();
    let outcome = fit_multipeak(&x, &spectrum, &mut inits, bg0, 0.0, 800);
    assert!(outcome.ndf > 0, "fit yakınsamadı");

    // Beklenen alan: çizgi şiddeti x ölçek (toplam sayım / toplam şiddet).
    let sum_intensity: f64 = lines.iter().map(|l| l.intensity).sum();
    let scale = cfg.total_peak_counts / sum_intensity;
    for (k, expected_energy) in [661.657_f64, 1173.228, 1332.492].into_iter().enumerate() {
        let expected_intensity = lines
            .iter()
            .find(|l| (l.energy - expected_energy).abs() < 1.0)
            .expect("çizgi kütüphanede")
            .intensity;
        let expected_area = expected_intensity * scale;
        let rel_err = (inits[k].amp / expected_area - 1.0).abs();
        assert!(
            rel_err <= max_err,
            "{expected_energy} keV alan bağıl hatası {rel_err:.4} > {max_err}"
        );
    }
}

/// z3: N42.42 gidiş-dönüş şema bütünlüğü + bozuk içerik reddi.
#[test]
fn z3_n4242_roundtrip_integrity() {
    let doc = N4242Document {
        source: "test & <cmp> \"q\" 'p'".to_string(),
        identifications: vec![
            N4242Identification {
                name: "Cs-137".to_string(),
                posterior: 0.97,
                matched_lines: 1,
                missed_strong: 0,
                lines: vec![N4242Line {
                    energy_kev: 661.657,
                    area: 1234.5,
                    intensity: 0.851,
                }],
            },
            N4242Identification {
                name: "Co-60".to_string(),
                posterior: 0.03,
                matched_lines: 0,
                missed_strong: 2,
                lines: vec![],
            },
        ],
        h10_svh: Some(1.2e-5),
        mda_bq: Some(4.2),
    };
    let xml = export_n4242(&doc);
    let back = import_n4242(&xml).expect("geçerli XML Err vermemeli");
    assert_eq!(back, doc, "gidiş-dönüş belge eşit değil");

    let malformed = [
        "bu xml değil",
        "<N42_42_Spectra source=\"x\"",
        "<N42_42_Spectra>",
        "<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"Cs-137\" posterior=\"abc\"",
        "<N42_42_Spectra source=\"x\"><IsotopeIdentification name=\"Cs-137\" posterior=\"1\" matched_lines=\"-1\"",
    ];
    for m in malformed {
        assert!(import_n4242(m).is_err(), "bozuk içerik kabul edildi: {m}");
    }
}
