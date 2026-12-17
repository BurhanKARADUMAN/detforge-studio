//! Sentetik spectrum üretimi: Co-60 + Cs-137 + Eu-152 çakışan pikler.
//!
//! Kalibrasyon lineer (`E = offset + kev_per_channel·ch`), çözünürlük
//! `FWHM² = fwhm_a + fwhm_b·E` modeliyle Gaussian pikler + Poisson gürültüsü
//! (+ isteğe bağlı tek saçılma Compton süreksizi) üretir.
//!
//! γ çizgi enerjileri/shiddetleri literatür tahminidir (NNDC yakın değerler);
//! testler iç tutarlılık (pik konumu, shiddet oranı, Poisson istatistiği)
//! doğrular, referans ölçüm iddiası yoktur.

use df_core::Rng;

/// Bir gamma çizgisi: enerji (keV) ve bozunum başına bağıl şiddet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LineSpec {
    pub energy: f64,
    pub intensity: f64,
}

/// Co-60: 1173.2 keV (%99.85), 1332.5 keV (%99.98).
pub const CO60_LINES: [LineSpec; 2] = [
    LineSpec {
        energy: 1173.228,
        intensity: 0.9985,
    },
    LineSpec {
        energy: 1332.492,
        intensity: 0.9998,
    },
];

/// Cs-137: 661.657 keV (%85.1, beta'dan sonra Ba-137m'dan).
pub const CS137_LINES: [LineSpec; 1] = [LineSpec {
    energy: 661.657,
    intensity: 0.851,
}];

/// Eu-152 seçili çizgileri (keV, shiddet) — literatüre yakın.
pub const EU152_LINES: [LineSpec; 7] = [
    LineSpec {
        energy: 121.78,
        intensity: 0.285,
    },
    LineSpec {
        energy: 244.697,
        intensity: 0.071,
    },
    LineSpec {
        energy: 344.278,
        intensity: 0.264,
    },
    LineSpec {
        energy: 778.904,
        intensity: 0.1293,
    },
    LineSpec {
        energy: 964.062,
        intensity: 0.152,
    },
    LineSpec {
        energy: 1112.078,
        intensity: 0.136,
    },
    LineSpec {
        energy: 1408.013,
        intensity: 0.209,
    },
];

/// Sentetik spectrum yapılandırması.
#[derive(Debug, Clone)]
pub struct SynthConfig {
    pub n_channels: usize,
    pub kev_per_channel: f64,
    /// `E(ch) = e_offset + kev_per_channel·ch`.
    pub e_offset: f64,
    /// `FWHM² = fwhm_a + fwhm_b·E` (keV cinsinden).
    pub fwhm_a: f64,
    pub fwhm_b: f64,
    /// Toplam beklenen pik sayımı (Poisson ortalaması toplamı).
    pub total_peak_counts: f64,
    /// İsteğe bağlı Compton süreksizi: kaynak gamma enerjisi ve beklenen saçılma sayımı.
    pub compton_source: Option<f64>,
    pub compton_counts: f64,
    /// Sabit arka plan sayımı (tüm kanallara eşit dağıtılmış ortalama).
    pub background_counts: f64,
}

impl SynthConfig {
    /// Makul varsayılanlar: 2048 kanal, ~0.73 keV/ch, Eu-152 gibi geniş spektrum.
    pub fn default_linear() -> Self {
        Self {
            n_channels: 2048,
            kev_per_channel: 0.73,
            e_offset: 0.0,
            fwhm_a: 4.0,
            fwhm_b: 0.0035,
            total_peak_counts: 2.0e5,
            compton_source: None,
            compton_counts: 0.0,
            background_counts: 0.0,
        }
    }
}

/// Bir enerji için kanal σ'si (Gaussian): `σ = sqrt(FWHM²)/2.3548`.
fn sigma_at_channel(cfg: &SynthConfig, energy: f64) -> f64 {
    // FWHM (keV) → σ (keV) → σ (kanal): kanal cinsinden σ için
    // kev_per_channel'e bölme şart; yoksa pikler 1/kev_per_channel kadar dar.
    let fwhm2 = cfg.fwhm_a + cfg.fwhm_b * energy;
    (fwhm2.max(1e-12).sqrt()) / 2.354_820_045_030_949_3 / cfg.kev_per_channel
}

/// `lines` için beklenen kanal başına ortalama (deterministik Gaussian shape).
///
/// Her çizginin kanal toplamı `intensity·scale`'dır (Gaussian birim alana
/// normalize edilir), böylece toplam beklenen sayım `total_peak_counts`'a eşit.
fn expected_peak_means(cfg: &SynthConfig, lines: &[LineSpec]) -> Vec<f64> {
    let total_intensity: f64 = lines.iter().map(|l| l.intensity).sum();
    let scale = if total_intensity > 0.0 {
        cfg.total_peak_counts / total_intensity
    } else {
        0.0
    };
    let mut means = vec![cfg.background_counts / cfg.n_channels as f64; cfg.n_channels];
    for line in lines {
        if line.intensity <= 0.0 || scale <= 0.0 {
            continue;
        }
        let mu = (line.energy - cfg.e_offset) / cfg.kev_per_channel;
        let sigma = sigma_at_channel(cfg, line.energy);
        let amp = line.intensity * scale / (sigma * (2.0 * std::f64::consts::PI).sqrt());
        for (ch, m) in means.iter_mut().enumerate() {
            let z = (ch as f64 - mu) / sigma;
            *m += amp * (-0.5 * z * z).exp();
        }
    }
    means
}

/// Sentetik spectrum: Gaussian pikler + Poisson gürültüsü (+ Compton süreksizi).
///
/// Dönen vektör kanal başına sayımdır (uzunluk `cfg.n_channels`).
pub fn synth_spectrum(cfg: &SynthConfig, lines: &[LineSpec], rng: &mut Rng) -> Vec<f64> {
    let mut means = expected_peak_means(cfg, lines);
    if let (Some(e_src), true) = (cfg.compton_source, cfg.compton_counts > 0.0) {
        let hist = crate::compton::compton_histogram(
            e_src,
            cfg.compton_counts as usize,
            cfg.kev_per_channel,
            rng,
        );
        for (ch, m) in means.iter_mut().enumerate().take(hist.len()) {
            *m += hist[ch];
        }
    }
    means
        .iter()
        .map(|&m| rng.next_poisson(m.max(0.0)) as f64)
        .collect()
}
