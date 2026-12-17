//! entegrasyon testleri: izotop kütüphanesi, Bayesian tanıma + yanlış-alarm,
//! N42.42 tarzı XML gidiş-dönüş, H*(10) doz hızı ve Currie MDA.
//!
//! Sayısal beklentiler iç tutarlılık içindir; kütüphane γ verileri literatür
//! tahminidir (bkz. `df_spectro::library` modül belgesi).

use df_core::Rng;
use df_spectro::*;

const REQUIRED_ISOTOPES: [&str; 11] = [
    "Cs-137", "Co-60", "K-40", "Am-241", "Ba-133", "Eu-152", "Na-22", "U-235", "U-238", "Th-232",
    "Ra-226",
];

#[test]
fn library_contains_all_required_isotopes() {
    for name in REQUIRED_ISOTOPES {
        let spec = find_isotope(name).unwrap_or_else(|| panic!("kütüphanede yok: {name}"));
        assert!(spec.h10_fluence_sv_cm2 > 0.0, "{name} doz katsayısı");
        assert!(spec.half_life_years > 0.0, "{name} yarı ömür");
        assert!(!spec.lines.is_empty(), "{name} çizgisi yok");
        for line in spec.lines {
            assert!(line.energy > 0.0, "{name} enerji");
            assert!(
                line.intensity > 0.0 && line.intensity <= 1.0,
                "{name} şiddet"
            );
        }
    }
    // Ada göre arama büyük/küçük harf duyarsız.
    assert!(find_isotope("cs-137").is_some());
    assert!(find_isotope("yok-999").is_none());
}

#[test]
fn bayes_identifies_pure_cs137() {
    let peaks: Vec<ObservedPeak> = find_isotope("Cs-137")
        .unwrap()
        .lines
        .iter()
        .map(|l| ObservedPeak {
            energy_kev: l.energy,
            area: 1000.0,
        })
        .collect();
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "Cs-137");
    assert!(ids[0].posterior > 0.5, "posterior = {}", ids[0].posterior);
    assert_eq!(ids[0].missed_strong, 0);
    assert!(!false_alarm(&ids, 0.5));
    // Posteriorlar normalize.
    let z: f64 = ids.iter().map(|r| r.posterior).sum();
    assert!((z - 1.0).abs() < 1e-9);
}

#[test]
fn bayes_identifies_mixed_cs137_co60_and_rejects_k40() {
    let mut peaks = Vec::new();
    for name in ["Cs-137", "Co-60"] {
        for line in find_isotope(name).unwrap().lines {
            peaks.push(ObservedPeak {
                energy_kev: line.energy,
                area: 500.0,
            });
        }
    }
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "Cs-137");
    assert_eq!(ids[1].name, "Co-60");
    // İki kaynak da tam eşleşti (log_evidence = 0) → softmax'ta eşit baskın;
    // diğer 9 izotop kaçırma cezası aldığından her biri ~0.43'tür (> 0.4).
    assert!(ids[0].posterior > 0.4 && ids[1].posterior > 0.4);
    assert!(ids[0].posterior >= ids[2].posterior);
    // K-40 (1460.8 keV) gözlenmedi: eşleşmesiz güçlü çizgi ceza almalı.
    let k40 = ids.iter().find(|r| r.name == "K-40").unwrap();
    assert_eq!(k40.matched_line_indices.len(), 0);
    assert!(k40.posterior < ids[0].posterior);
}

#[test]
fn bayes_identifies_single_line_isotopes() {
    // K-40 tek çizgisi (1460.754): doğru izotop baskın çıkmalı.
    let peaks = vec![ObservedPeak {
        energy_kev: 1460.754,
        area: 100.0,
    }];
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "K-40");
    assert!(ids[0].posterior > 0.5);
    // Am-241 59.533 keV.
    let peaks = vec![ObservedPeak {
        energy_kev: 59.533,
        area: 100.0,
    }];
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "Am-241");
    assert!(ids[0].posterior > 0.5);
}

#[test]
fn false_alarm_on_background_only() {
    // Pik yok → hiçbir izotop baskın değil (en yüksek posterior < 0.5).
    let ids = identify(&[], &IdentifyOptions::default());
    assert!(false_alarm(&ids, 0.5));
    let z: f64 = ids.iter().map(|r| r.posterior).sum();
    assert!((z - 1.0).abs() < 1e-9);
    assert!(ids.iter().all(|r| r.posterior < 0.5));
    // Rastgele gürültü piki (kütüphaneye uzak) da yanlış-alarmı tetiklememeli
    // ama baskın bir tanım üretmemeli.
    let peaks = vec![ObservedPeak {
        energy_kev: 720.0, // hiçbir kütüphane çizgisine 3 keV içinde değil
        area: 1.0,
    }];
    let ids = identify(&peaks, &IdentifyOptions::default());
    assert!(false_alarm(&ids, 0.5));
}

#[test]
fn end_to_end_poisson_spectrum_identifies_cs137() {
    // Sentetik Poisson spektrumu → pik bulma → Bayesian tanıma.
    let mut cfg = SynthConfig::default_linear();
    cfg.total_peak_counts = 2.0e5;
    cfg.background_counts = 1.0e4;
    let mut rng = Rng::new(42);
    let spec = synth_spectrum(&cfg, library_spec_lines("Cs-137"), &mut rng);
    let peaks = find_peaks(&spec, 8, 32, 100.0);
    let observed: Vec<ObservedPeak> = peaks
        .iter()
        .map(|p| ObservedPeak {
            energy_kev: cfg.e_offset + cfg.kev_per_channel * p.index as f64,
            area: p.height,
        })
        .collect();
    let ids = identify(&observed, &IdentifyOptions::default());
    assert_eq!(ids[0].name, "Cs-137");
    assert!(ids[0].posterior > 0.5);
}

fn library_spec_lines(name: &str) -> &'static [LineSpec] {
    find_isotope(name).unwrap().lines
}

// ---------------------------------------------------------------- n4242.rs

#[test]
fn n4242_roundtrip_preserves_document() {
    let doc = N4242Document {
        source: "test & <src> \"quoted\"".to_string(),
        identifications: vec![N4242Identification {
            name: "Cs-137".to_string(),
            posterior: 0.97,
            matched_lines: 1,
            missed_strong: 0,
            lines: vec![N4242Line {
                energy_kev: 661.657,
                area: 1234.0,
                intensity: 0.851,
            }],
        }],
        h10_svh: Some(1.25e-5),
        mda_bq: Some(3.75),
    };
    let xml = export_n4242(&doc);
    let back = import_n4242(&xml).expect("roundtrip");
    assert_eq!(back.source, doc.source);
    assert_eq!(back.identifications.len(), 1);
    assert_eq!(back.identifications[0].name, "Cs-137");
    assert!((back.identifications[0].posterior - 0.97).abs() < 1e-12);
    assert_eq!(back.identifications[0].lines[0].energy_kev, 661.657);
    assert!((back.h10_svh.unwrap() - 1.25e-5).abs() < 1e-18);
    assert!((back.mda_bq.unwrap() - 3.75).abs() < 1e-12);
    // İdempotent: tekrar dışa aktarım aynı belgeyi üretir.
    assert_eq!(export_n4242(&back), xml);
}

#[test]
fn n4242_rejects_malformed_input() {
    // Kök eleman yok.
    assert!(import_n4242("<foo/>").is_err());
    // Bitmemiş etiket.
    assert!(import_n4242("<N42_42_Spectra source=\"x\"").is_err());
    // sayı olmayan posterior.
    let bad = "<N42_42_Spectra source=\"x\">\n\
               <IsotopeIdentification name=\"Cs-137\" posterior=\"yok\" matched_lines=\"1\" missed_strong=\"0\"/>\n\
               </N42_42_Spectra>";
    assert!(import_n4242(bad).is_err());
    // Eksik attrs.
    let bad2 = "<N42_42_Spectra><IsotopeIdentification name=\"Cs-137\"/></N42_42_Spectra>";
    assert!(import_n4242(bad2).is_err());
    // Geçerli ama boş belge.
    let ok = import_n4242("<N42_42_Spectra source=\"\"> </N42_42_Spectra>").unwrap();
    assert!(ok.identifications.is_empty());
    assert!(ok.h10_svh.is_none());
}

// ---------------------------------------------------------------- dose.rs

#[test]
fn dose_linearity_and_table_coverage() {
    let items = vec![AmbientDoseItem {
        isotope: "Cs-137".to_string(),
        fluence_ph_cm2_s: 1.0e4,
    }];
    let r1 = ambient_dose_rate_h10(&items).unwrap();
    let items2 = vec![AmbientDoseItem {
        isotope: "Cs-137".to_string(),
        fluence_ph_cm2_s: 2.0e4,
    }];
    let r2 = ambient_dose_rate_h10(&items2).unwrap();
    // Lineerlik: akı 2× → doz 2×.
    assert!((r2[0].h10_svh / r1[0].h10_svh - 2.0).abs() < 1e-9);
    // Formül: Φ·k·3600.
    let k = h10_coefficient("Cs-137").unwrap();
    assert!((r1[0].h10_svh - 1.0e4 * k * 3600.0).abs() < 1e-18);
    // Tablo kapsama: kütüphanedeki her izotop için katsayı var.
    let table = library_coefficient_table();
    for &(name, coef) in &table {
        assert!(coef > 0.0, "{name}");
        assert!(h10_coefficient(name).is_some());
    }
    assert_eq!(table.len(), LIBRARY.len());
    // Bilinmeyen izotop → hata (sessiz yutma yok).
    assert!(ambient_dose_rate_h10(&[AmbientDoseItem {
        isotope: "yok-999".to_string(),
        fluence_ph_cm2_s: 1.0,
    }])
    .is_err());
    // Negatif akı → hata.
    assert!(ambient_dose_rate_h10(&[AmbientDoseItem {
        isotope: "Cs-137".to_string(),
        fluence_ph_cm2_s: -1.0,
    }])
    .is_err());
}

// ---------------------------------------------------------------- mda.rs

#[test]
fn currie_mda_formulas_and_monotonicity() {
    // Klasik Currie: L_D = 2.71 + 4.65·√B, L_C = 2.33·√B.
    let b = 100.0;
    assert!((currie_ld(b) - (2.71 + 4.65 * 10.0)).abs() < 1e-12);
    assert!((currie_lc(b) - 23.3).abs() < 1e-12);
    // Monoton artan: B ↑ → L_D ↑.
    assert!(currie_ld(400.0) > currie_ld(100.0));
    assert!(currie_ld(0.0) > 0.0);
    // Eşleştirilmiş boş örnek: B₁+B₂ varyansı.
    assert!((currie_ld_paired(50.0, 50.0) - currie_ld(100.0)).abs() < 1e-12);
    // MDA formülü ve ölçekler: mda = L_D/(ε·Y·t) → t 2× → MDA yarıya.
    let input = MdaLineInput {
        line_intensity: 0.851,
        efficiency: 0.02,
        background_counts: 100.0,
        live_time_s: 1000.0,
    };
    let m = currie_mda(&input).unwrap();
    let expected = currie_ld(100.0) / (0.02 * 0.851 * 1000.0);
    assert!((m.mda_bq - expected).abs() < 1e-9);
    let input2 = MdaLineInput {
        live_time_s: 2000.0,
        ..input
    };
    let m2 = currie_mda(&input2).unwrap();
    assert!((m2.mda_bq * 2.0 - m.mda_bq).abs() < 1e-9);
    // Tanımsız girdi → None (sayı uydurulmaz).
    assert!(currie_mda(&MdaLineInput {
        efficiency: 0.0,
        ..input
    })
    .is_none());
    assert!(currie_mda(&MdaLineInput {
        line_intensity: 0.0,
        ..input
    })
    .is_none());
    assert!(currie_mda(&MdaLineInput {
        live_time_s: 0.0,
        ..input
    })
    .is_none());
}
