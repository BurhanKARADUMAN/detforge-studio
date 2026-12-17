//! Otomatik izotop kütüphanesi ve Bayesian olasılıksal tanıma.
//!
//! Kütüphane: Cs-137, Co-60, K-40, Am-241, Ba-133, Eu-152, Na-22, U-235,
//! U-238, Th-232, Ra-226. γ çizgi enerjileri/shiddetleri literatür **tahmini**
//! değerlerdir (NNDC mertebesi); testler iç tutarlılığı doğrular, referans
//! ölçüm iddiası yoktur. U-238/Th-232 girdileri doğrudan çizgi yerine denges
//! (seçili) yavrularının işaret çizgilerini içerir (seküler denge varsayımı).
//!
//! Tanıma modeli (naive-Bayes, Gauss enerji-eşleşmesi):
//! - Her gözlenen pik için kütüphane çizgisiyle eşleşme toleransı `tol` içinde
//!   bir-bir açgözlü eşleşme yapılır.
//! - Eşleşen çizgi başına log-likelihood: `−½·(ΔE/tol)²`.
//! - Eşleşmemiş **güçlü** çizgi (şiddet ≥ `min_strong_intensity`) başına
//!   ceza: `−missed_penalty`.
//! - Posterior = softmax(log_evidence) (düz prior varsayımı).

use crate::synthetic::LineSpec;

/// Kütüphanedeki bir izotop girdisi.
#[derive(Debug, Clone)]
pub struct IsotopeSpec {
    /// İzotop adı (ör. "Cs-137").
    pub name: &'static str,
    /// Yarıl ömür (yıl) — literatür tahmini.
    pub half_life_years: f64,
    /// γ çizgileri (enerji keV, bozunum başına bağıl şiddet).
    pub lines: &'static [LineSpec],
    /// Etkin H*(10) dönüşüm katsayısı (Sv·cm²/foton akısı) — bkz. `crate::dose`.
    pub h10_fluence_sv_cm2: f64,
}

/// Tam kütüphane (sabit, sırası değişmez).
pub const LIBRARY: [IsotopeSpec; 11] = [
    // --- Basit/tek çizgili veya az çizgili izotoplar ---
    IsotopeSpec {
        name: "Am-241",
        half_life_years: 432.2,
        lines: &[
            LineSpec {
                energy: 59.533,
                intensity: 0.359,
            },
            LineSpec {
                energy: 26.346,
                intensity: 0.0215,
            },
        ],
        h10_fluence_sv_cm2: 1.5e-11,
    },
    IsotopeSpec {
        name: "Cs-137",
        half_life_years: 30.08,
        lines: &crate::synthetic::CS137_LINES,
        h10_fluence_sv_cm2: 1.0e-12,
    },
    IsotopeSpec {
        name: "Ba-133",
        half_life_years: 10.551,
        lines: &[
            LineSpec {
                energy: 80.998,
                intensity: 0.326,
            },
            LineSpec {
                energy: 276.399,
                intensity: 0.0706,
            },
            LineSpec {
                energy: 302.851,
                intensity: 0.111,
            },
            LineSpec {
                energy: 356.013,
                intensity: 0.621,
            },
        ],
        h10_fluence_sv_cm2: 3.0e-12,
    },
    IsotopeSpec {
        name: "K-40",
        half_life_years: 1.248e9,
        lines: &[LineSpec {
            energy: 1460.754,
            intensity: 0.1055,
        }],
        h10_fluence_sv_cm2: 5.0e-13,
    },
    IsotopeSpec {
        name: "Na-22",
        half_life_years: 2.6026,
        lines: &[
            LineSpec {
                energy: 510.999,
                intensity: 0.903,
            },
            LineSpec {
                energy: 1274.539,
                intensity: 0.9996,
            },
        ],
        h10_fluence_sv_cm2: 8.0e-13,
    },
    IsotopeSpec {
        name: "Co-60",
        half_life_years: 5.2714,
        lines: &crate::synthetic::CO60_LINES,
        h10_fluence_sv_cm2: 5.5e-13,
    },
    // --- Çok çizgili / zincir izotoplar ---
    IsotopeSpec {
        name: "Eu-152",
        half_life_years: 13.54,
        lines: &crate::synthetic::EU152_LINES,
        h10_fluence_sv_cm2: 2.0e-12,
    },
    IsotopeSpec {
        name: "U-235",
        half_life_years: 7.04e8,
        lines: &[
            LineSpec {
                energy: 185.716,
                intensity: 0.572,
            },
            LineSpec {
                energy: 143.781,
                intensity: 0.107,
            },
        ],
        h10_fluence_sv_cm2: 6.0e-12,
    },
    // U-238'in kendisi pratik olarak γ ışıması vermez; işaret çizgileri yavru
    // (Pa-234m ~1001 keV, Th-234/X ~63 keV) üzerinden, seküler denge varsayımıyla.
    IsotopeSpec {
        name: "U-238",
        half_life_years: 4.468e9,
        lines: &[
            LineSpec {
                energy: 63.297,
                intensity: 0.045,
            },
            LineSpec {
                energy: 1001.0,
                intensity: 0.6,
            },
        ],
        h10_fluence_sv_cm2: 1.0e-11,
    },
    // Th-232 zinciri (seküler denge): Pb-212/Bi-212/Tl-208/Ac-228 işaret çizgileri.
    IsotopeSpec {
        name: "Th-232",
        half_life_years: 1.405e10,
        lines: &[
            LineSpec {
                energy: 238.632,
                intensity: 0.436,
            },
            LineSpec {
                energy: 583.191,
                intensity: 0.309,
            },
            LineSpec {
                energy: 911.201,
                intensity: 0.258,
            },
            LineSpec {
                energy: 2614.511,
                intensity: 0.359,
            },
        ],
        h10_fluence_sv_cm2: 1.5e-12,
    },
    // Ra-226 kendisi (186.2) + Pb-214/Bi-214 yavru çizgileri (seküler denge).
    IsotopeSpec {
        name: "Ra-226",
        half_life_years: 1600.0,
        lines: &[
            LineSpec {
                energy: 186.211,
                intensity: 0.0359,
            },
            LineSpec {
                energy: 295.224,
                intensity: 0.185,
            },
            LineSpec {
                energy: 351.932,
                intensity: 0.356,
            },
            LineSpec {
                energy: 609.312,
                intensity: 0.454,
            },
            LineSpec {
                energy: 1120.287,
                intensity: 0.149,
            },
            LineSpec {
                energy: 1764.494,
                intensity: 0.153,
            },
        ],
        h10_fluence_sv_cm2: 2.5e-12,
    },
];

/// Ada göre kütüphane girdisi arar (büyük/küçük harf duyarsız).
pub fn find_isotope(name: &str) -> Option<&'static IsotopeSpec> {
    LIBRARY.iter().find(|s| s.name.eq_ignore_ascii_case(name))
}

/// Gözlenen (ölçülen/bulunan) bir pik: enerji (keV) ve alan (sayım).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObservedPeak {
    pub energy_kev: f64,
    pub area: f64,
}

/// Tanıma seçenekleri.
#[derive(Debug, Clone)]
pub struct IdentifyOptions {
    /// Enerji eşleşme toleransı (keV, mutlak).
    pub energy_tol_kev: f64,
    /// Eşleşmemiş güçlü çizgi başına log-ceza.
    pub missed_penalty: f64,
    /// "Güçlü çizgi" şiddet eşiği (bozunum başına bağıl şiddet).
    pub min_strong_intensity: f64,
}

impl Default for IdentifyOptions {
    fn default() -> Self {
        Self {
            energy_tol_kev: 3.0,
            missed_penalty: 2.0,
            min_strong_intensity: 0.05,
        }
    }
}

/// Bir izotop için tanıma sonucu.
#[derive(Debug, Clone)]
pub struct IsotopeIdentification {
    /// İzotop adı.
    pub name: String,
    /// Bayesçi posterior (kütüphane toplamı üzerinden normalize, Σ = 1).
    pub posterior: f64,
    /// Log-kanıt (eşleşme likelihood'leri − kaçırma cezaları).
    pub log_evidence: f64,
    /// Eşleşen kütüphane çizgi indeksleri (`IsotopeSpec::lines` içinde).
    pub matched_line_indices: Vec<usize>,
    /// Eşleşmemiş güçlü çizgi sayısı.
    pub missed_strong: usize,
}

/// Kütüphane üzerinden Bayesian tanıma: posteriorlara göre azalan sıralı.
///
/// `peaks` boşsa tüm izotoplar için posterior eşit (1/N) döner.
pub fn identify(peaks: &[ObservedPeak], opts: &IdentifyOptions) -> Vec<IsotopeIdentification> {
    assert!(opts.energy_tol_kev > 0.0);
    let mut scores: Vec<(usize, f64, Vec<usize>, usize)> = Vec::new();
    for (iso_idx, spec) in LIBRARY.iter().enumerate() {
        let (log_ev, matched, missed) = score_isotope(spec, peaks, opts);
        scores.push((iso_idx, log_ev, matched, missed));
    }
    // softmax(log_evidence) — düz prior.
    let max_ev = scores.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
    let mut out: Vec<IsotopeIdentification> = scores
        .into_iter()
        .map(|(iso_idx, log_ev, matched, missed)| IsotopeIdentification {
            name: LIBRARY[iso_idx].name.to_string(),
            posterior: ((log_ev - max_ev).exp()),
            log_evidence: log_ev,
            matched_line_indices: matched,
            missed_strong: missed,
        })
        .collect();
    let z: f64 = out.iter().map(|r| r.posterior).sum();
    for r in out.iter_mut() {
        r.posterior /= z;
    }
    out.sort_by(|a, b| b.posterior.partial_cmp(&a.posterior).unwrap());
    out
}

fn score_isotope(
    spec: &IsotopeSpec,
    peaks: &[ObservedPeak],
    opts: &IdentifyOptions,
) -> (f64, Vec<usize>, usize) {
    let mut used_lines = vec![false; spec.lines.len()];
    let mut log_ev = 0.0;
    let mut matched: Vec<usize> = Vec::new();
    // Büyük alanlı pikler önce eşleşsin (açgözlü ama alan-sıralı).
    let mut order: Vec<usize> = (0..peaks.len()).collect();
    order.sort_by(|&a, &b| peaks[b].area.partial_cmp(&peaks[a].area).unwrap());
    for &pi in &order {
        let e = peaks[pi].energy_kev;
        let mut best: Option<(usize, f64)> = None; // (line_idx, |ΔE|)
        for (li, line) in spec.lines.iter().enumerate() {
            if used_lines[li] {
                continue;
            }
            let d = (line.energy - e).abs();
            if d <= opts.energy_tol_kev && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                best = Some((li, d));
            }
        }
        if let Some((li, d)) = best {
            used_lines[li] = true;
            matched.push(li);
            let x = d / opts.energy_tol_kev;
            log_ev += -0.5 * x * x;
        }
    }
    matched.sort();
    let missed = spec
        .lines
        .iter()
        .zip(used_lines.iter())
        .filter(|(line, used)| !**used && line.intensity >= opts.min_strong_intensity)
        .count();
    log_ev -= opts.missed_penalty * missed as f64;
    (log_ev, matched, missed)
}

/// Yanlış-alarm bayrağı: en yüksek posterior eşik altındaysa `true`.
///
/// Eşik `0.5`: kütüphane posteriorları normalize olduğundan tek bir izotopun
/// baskın olması için > 0.5 gerekir.
pub fn false_alarm(identifications: &[IsotopeIdentification], threshold: f64) -> bool {
    match identifications.first() {
        None => true,
        Some(top) => top.posterior < threshold,
    }
}
