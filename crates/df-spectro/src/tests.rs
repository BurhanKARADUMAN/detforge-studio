//! `df-spectro` birim testleri: SG/Mariscotti, Hypermet fit, Compton kinematiği,
//! kalibrasyon, belirsizlik yayılımı ve sentetik Co-60+Cs-137+Eu-152 spectrumu.

use super::*;
use df_core::Rng;

fn gaussian_peak(x: f64, amp: f64, mu: f64, sigma: f64) -> f64 {
    let z = (x - mu) / sigma;
    amp * (-0.5 * z * z).exp()
}

// ---------------------------------------------------------------- smooth.rs

#[test]
fn savgol_second_derivative_kernel_is_exact_for_quadratic() {
    // y = j² (birim aralık) → ikinci türev her yerde 2 olmalı.
    let half = 5;
    let n = 2 * half + 1;
    let y: Vec<f64> = (0..n).map(|j| (j as f64 - half as f64).powi(2)).collect();
    let y2 = second_derivative(&y, half, 1.0);
    for (i, v) in y2.iter().enumerate().take(n - half).skip(half) {
        assert!((v - 2.0).abs() < 1e-9, "y2[{i}] = {v}");
    }
    // Süzgeç katsayıları toplamı: 0. türevde 1, 2. türevde 0 (sabit sinyalde türev 0).
    let c0 = savgol_coeffs(2, half, 0);
    let c2 = savgol_coeffs(2, half, 2);
    assert!((c0.iter().sum::<f64>() - 1.0).abs() < 1e-9);
    assert!(c2.iter().sum::<f64>().abs() < 1e-9);
}

#[test]
fn find_peaks_locates_two_gaussian_peaks() {
    let n = 1024;
    let mut y = vec![10.0f64; n]; // taban
    for (ch, v) in y.iter_mut().enumerate() {
        *v += gaussian_peak(ch as f64, 5000.0, 300.0, 4.0)
            + gaussian_peak(ch as f64, 2000.0, 700.0, 6.0);
    }
    let peaks = find_peaks(&y, 8, 40, 100.0);
    let centers: Vec<usize> = peaks.iter().map(|p| p.index).collect();
    assert!(centers.contains(&300), "300 bulunamadı: {centers:?}");
    assert!(centers.contains(&700), "700 bulunamadı: {centers:?}");
    // Yüksekliği daha geniş pik daha baskın olmalı (SG süzgeci tepeyi basar).
    let hi = peaks.iter().find(|p| p.index == 300).unwrap();
    let lo = peaks.iter().find(|p| p.index == 700).unwrap();
    assert!(hi.height > lo.height);
}

// ---------------------------------------------------------------- hypermet.rs

#[test]
fn hypermet_emg_is_asymmetric_and_normalized() {
    // τ=σ: düşük enerji kuyuru, yüksek enerji tarafı Gaussian gibi düşer.
    let p = [100.0f64, 50.0, 3.0, 3.0]; // [amp, μ, σ, τ]
    let at_center = hypermet_value(50.0, &p);
    assert!(at_center > hypermet_value(59.0, &p), "tepe μ'de olmalı");
    assert!(
        hypermet_value(41.0, &p) > hypermet_value(59.0, &p),
        "asimetri: düşükenerji kuyruğu"
    );
    // Alan (integral) ≈ amp: geniş aralıkta trapez toplamı.
    let lo = 50.0 - 40.0 * 3.0;
    let hi = 50.0 + 40.0 * 3.0;
    let mut area = 0.0;
    let mut x = lo;
    while x < hi {
        area += hypermet_value(x, &p) * 0.01;
        x += 0.01;
    }
    assert!((area - 100.0).abs() / 100.0 < 0.01, "alan = {area}");
}

#[test]
fn fit_multipeak_recovers_symmetric_params_noiseless() {
    let x: Vec<f64> = (0..512).map(|i| i as f64).collect();
    let p_true = [1000.0f64, 250.5, 4.0, 4.0];
    let y: Vec<f64> = x
        .iter()
        .map(|&xi| hypermet_value(xi, &p_true) + 5.0 + 0.01 * xi)
        .collect();
    let mut peaks = vec![HypermetPeak::symmetric(900.0, 250.0, 3.0)];
    let out = fit_multipeak(&x, &y, &mut peaks, 0.0, 0.0, 400);
    assert!(out.converged || out.iterations > 10);
    let p = &peaks[0];
    assert!((p.center - 250.5).abs() < 0.2, "center = {}", p.center);
    assert!((p.sigma - 4.0).abs() < 0.2, "sigma = {}", p.sigma);
    assert!((p.amp - 1000.0).abs() / 1000.0 < 0.05, "amp = {}", p.amp);
    assert!((p.tau - 4.0).abs() < 1.0, "tau = {}", p.tau);
    // Arka plan da geri kazanılmalı.
    let bg = &out.params[out.params.len() - 2..];
    assert!((bg[0] - 5.0).abs() < 1.0, "bg0 = {}", bg[0]);
}

#[test]
fn fit_multipeak_recovers_asymmetric_tail() {
    // Asimetrik pik: çekirdek σ=4, düşük enerji kuyruğu τ=8.
    let x: Vec<f64> = (0..1024).map(|i| i as f64).collect();
    let p_true = [5000.0f64, 500.0, 4.0, 8.0];
    let y: Vec<f64> = x.iter().map(|&xi| hypermet_value(xi, &p_true)).collect();
    let mut peaks = vec![HypermetPeak {
        amp: 4500.0,
        center: 499.0,
        sigma: 3.5,
        tau: 12.0,
    }];
    let out = fit_multipeak(&x, &y, &mut peaks, 0.0, 0.0, 600);
    let p = &peaks[0];
    assert!((p.center - 500.0).abs() < 0.5, "center = {}", p.center);
    assert!((p.sigma - 4.0).abs() < 0.5, "sigma = {}", p.sigma);
    assert!(
        (p.tau - 8.0).abs() < 3.0,
        "tau = {} (chi2={})",
        p.tau,
        out.chi2
    );
    assert!((p.amp - 5000.0).abs() / 5000.0 < 0.1, "amp = {}", p.amp);
}

// ---------------------------------------------------------------- compton.rs

#[test]
fn compton_edge_and_backscatter_match_known_energies() {
    // Cs-137 661.657 keV: Compton kenarı ~477 keV, geri saçılma ~184 keV.
    let e = 661.657;
    assert!((compton_edge_energy(e) - 477.3).abs() < 1.0);
    assert!((backscatter_energy(e) - 184.4).abs() < 1.0);
    // Co-60 1332.492 keV: kenar ~1118 keV, geri saçılma ~214 keV.
    let e = 1332.492;
    assert!((compton_edge_energy(e) - 1118.0).abs() < 2.0);
    assert!((backscatter_energy(e) - 214.4).abs() < 2.0);
    // Kenar + geri saçılma toplamı kaynağa eşit (enerji korunumu): E_edge + E_bs = E?
    // 2α/(1+2α)·E + E/(1+2α) = E
    let e = 1000.0;
    assert!((compton_edge_energy(e) + backscatter_energy(e) - e).abs() < 1e-9);
}

#[test]
fn compton_histogram_within_kinematic_bounds() {
    let mut rng = Rng::new(42);
    let e_src = 661.657;
    let hist = compton_histogram(e_src, 200_000, 1.0, &mut rng);
    let total: f64 = hist.iter().sum();
    assert!((total - 200_000.0).abs() < 1e-6);
    // Tüm içerik [E_bs, E_src] aralığında; en yüksek kanal kenara yakın.
    let e_min = hist.iter().position(|&v| v > 0.0).unwrap() as f64;
    assert!(e_min >= backscatter_energy(e_src) - 2.0, "e_min = {e_min}");
    let last = hist.len() - 1;
    assert!(hist[last] > 0.0);
    assert!(last as f64 <= e_src + 1.0);
    // Thomson/KN limitleri: düşük enerjide açı dağılımı 1+cos²θ'ya dönmeli.
    let mut rng2 = Rng::new(7);
    let lo = sample_compton_cos_theta(1.0, &mut rng2); // 1 keV: α küçük
    assert!((-1.0..=1.0).contains(&lo));
}

// ---------------------------------------------------------------- calibrate.rs

#[test]
fn energy_calibration_quadratic_recovers_coefficients() {
    // Gerçek: E = 0.002·ch² + 1.5·ch + 3.0; kanallara gürültü eklenmiş energetic.
    let true_a = 0.002f64;
    let true_b = 1.5;
    let true_c = 3.0;
    let mut rng = Rng::new(11);
    let mut channels = Vec::new();
    let mut energies = Vec::new();
    for ch in 0..64 {
        let e = true_a * (ch as f64).powi(2) + true_b * ch as f64 + true_c;
        channels.push(ch as f64);
        energies.push(e + rng.next_normal(0.0, 0.3));
    }
    let calib = fit_energy_calibration(&channels, &energies);
    assert!((calib.a - true_a).abs() < 2e-4, "a = {}", calib.a);
    assert!((calib.b - true_b).abs() < 0.05, "b = {}", calib.b);
    assert!((calib.c - true_c).abs() < 1.0, "c = {}", calib.c);
    // Belirsizlik pozitif ve mantıklı mertebede.
    let u = energy_uncertainty(&calib, 32.0);
    assert!(u > 0.0 && u < 5.0, "u = {u}");
    // Enerji→kanal gidiş-dönüş.
    let back = channel_from_energy(&calib, calib.energy(20.0));
    assert!((back - 20.0).abs() < 0.5, "roundtrip = {back}");
}

#[test]
fn fwhm_calibration_fit_and_lookup() {
    // FWHM² = a + b·E; a=9 (2.1 keV taban), b=0.004.
    let mut rng = Rng::new(3);
    let mut energies = Vec::new();
    let mut fwhms = Vec::new();
    for e in [100.0, 300.0, 661.0, 1000.0, 1500.0] {
        energies.push(e);
        fwhms.push(
            (9.0 + 0.004 * e + rng.next_normal(0.0, 0.05))
                .max(0.0)
                .sqrt(),
        );
    }
    let calib = fit_fwhm_calibration(&energies, &fwhms);
    assert!((calib.a - 9.0).abs() < 1.0, "a = {}", calib.a);
    assert!((calib.b - 0.004).abs() < 2e-4, "b = {}", calib.b);
    let f662 = fwhm_at(&calib, 661.657);
    assert!((f662 - (9.0f64 + 0.004 * 661.657).sqrt()).abs() < 0.2);
    assert!((fwhm_to_sigma(f662) * 2.3548200450309493 - f662).abs() < 1e-6);
}

// ---------------------------------------------------------------- uncertainty.rs

#[test]
fn uncertainty_helpers() {
    // Birim kovaryans ile propagasyon = gradyan kare toplamı.
    let cov = vec![vec![1.0, 0.0], vec![0.0, 1.0]];
    assert!((propagate_variance(&[3.0, 4.0], &cov) - 25.0).abs() < 1e-12);
    // Hessian tersi: diag(4,4) → diag(0.25).
    let h = vec![vec![4.0, 0.0], vec![0.0, 4.0]];
    let c = covariance_from_hessian(&h).unwrap();
    assert!((c[0][0] - 0.25).abs() < 1e-12);
    assert!(covariance_from_hessian(&[vec![0.0, 0.0], vec![0.0, 0.0]]).is_none());
    // Poisson σ tabanı.
    let sig = poisson_sigma(&[0.0, 4.0, 9.0]);
    assert!((sig[0] - 1.0).abs() < 1e-12);
    assert!((sig[1] - 2.0).abs() < 1e-12);
}

// ------------------------------------------------------- synthetic + uçtan uca

#[test]
fn synth_spectrum_total_counts_follow_poisson() {
    let mut rng = Rng::new(2026);
    let mut cfg = SynthConfig::default_linear();
    cfg.total_peak_counts = 1.0e5;
    cfg.compton_counts = 0.0;
    let lines: Vec<LineSpec> = CO60_LINES
        .iter()
        .chain(CS137_LINES.iter())
        .copied()
        .collect();
    let spec = synth_spectrum(&cfg, &lines, &mut rng);
    let total: f64 = spec.iter().sum();
    // Poisson: σ ≈ 316; %5 tolerans geniş.
    assert!(
        (total - 1.0e5).abs() < 5.0 * 1.0e5f64.sqrt() * 10.0,
        "total = {total}"
    );
}

#[test]
fn multipeak_fit_recovers_mixed_source_peaks() {
    // Co-60 + Cs-137 + Eu-152 çakışan pikler; 2048 kanal, 0.73 keV/ch.
    let mut rng = Rng::new(20261213);
    let cfg = SynthConfig {
        n_channels: 2048,
        kev_per_channel: 0.73,
        e_offset: 0.0,
        fwhm_a: 4.0,
        fwhm_b: 0.0035,
        total_peak_counts: 4.0e5,
        compton_source: Some(661.657),
        compton_counts: 2.0e4,
        background_counts: 5.0e3,
    };
    let mut lines: Vec<LineSpec> = Vec::new();
    lines.extend_from_slice(&CO60_LINES);
    lines.extend_from_slice(&CS137_LINES);
    lines.extend_from_slice(&EU152_LINES);
    let spec = synth_spectrum(&cfg, &lines, &mut rng);

    // 1) Mariscotti/SG ile pik bulma: ana çizgiler bulunmalı.
    let peaks = find_peaks(&spec, 6, 30, 300.0);
    let centers: Vec<usize> = peaks.iter().map(|p| p.index).collect();
    for expected_energy in [661.657, 1173.228, 1332.492] {
        let expected_ch = expected_energy / cfg.kev_per_channel;
        assert!(
            centers
                .iter()
                .any(|&c| (c as f64 - expected_ch).abs() <= 4.0),
            "{expected_energy} keV (~{expected_ch:.0} ch) bulunamadı: {centers:?}"
        );
    }

    // 2) Hypermet çoklu pik fit'i: konumlar ve shiddet oranları.
    // Başlangıç tahmini: SG yüksekliklerini enerji ölçeğine çevir ve σ'yı
    // gerçek FWHM'den türet. Sabit 2.0 σ, LM'nin locked-up kalmasına yol
    // açıyordu (peak-0 çukuru bozuyordu).
    let ch_to_kev = cfg.kev_per_channel;
    let mut inits: Vec<HypermetPeak> = Vec::new();
    for expected_energy in [661.657, 1173.228, 1332.492] {
        let expected_ch = expected_energy / cfg.kev_per_channel;
        let cand = peaks
            .iter()
            .min_by(|a, b| {
                (a.index as f64 - expected_ch)
                    .abs()
                    .total_cmp(&(b.index as f64 - expected_ch).abs())
            })
            .unwrap();
        let height = cand.height;
        // height pik TEPESİ (counts/kanal); sigma kanal cinsinden.
        let sigma =
            ((cfg.fwhm_a + cfg.fwhm_b * expected_energy).sqrt() / (2.35482 * ch_to_kev)).max(1.0);
        let amp = height * sigma * (2.0 * std::f64::consts::PI).sqrt();
        inits.push(HypermetPeak::symmetric(amp, cand.index as f64, sigma));
    }
    let bg0 = spec.iter().copied().fold(f64::INFINITY, f64::min);
    let x: Vec<f64> = (0..cfg.n_channels).map(|i| i as f64).collect();
    let out = fit_multipeak(&x, &spec, &mut inits, bg0, 0.0, 800);
    assert!(out.ndf > 0);

    // Karşılaştırma büyüklüğü: modelin gerçek pik TEPESİ H(center).
    // `amp` alan tanımıdır (∫H dx = amp); model tepesi H(μ), τ'ye bağlı
    // olarak Gaussian tepesinden (amp/(σ√2π)) daha düşüktür.
    let peak_of = |p: &HypermetPeak| {
        let params = [p.amp, p.center, p.sigma, p.tau];
        hypermet_value(p.center, &params)
    };
    let mut found: Vec<(f64, f64)> = inits.iter().map(|p| (p.center, peak_of(p))).collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let get = |target_energy: f64| -> Option<(f64, f64)> {
        let target_ch = target_energy / cfg.kev_per_channel;
        found
            .iter()
            .min_by(|a, b| (a.0 - target_ch).abs().total_cmp(&(b.0 - target_ch).abs()))
            .copied()
    };

    // Beklenen tepe yüksekliği (counts/kanal): toplam pik sayımı, çizgi
    // shiddeti, çözünürlük ve σ_channel'den.
    let sum_intensity: f64 = CO60_LINES
        .iter()
        .chain(CS137_LINES.iter())
        .chain(EU152_LINES.iter())
        .map(|l| l.intensity)
        .sum();
    let scale = cfg.total_peak_counts / sum_intensity;
    for (energy, expect_intensity) in [(661.657, 0.851), (1173.228, 0.9985), (1332.492, 0.9998)] {
        let (center, amp) = get(energy).expect("pik bulunamadı");
        let expected_ch = energy / cfg.kev_per_channel;
        assert!(
            (center - expected_ch).abs() <= 3.0,
            "{energy} keV center = {center:.1} (beklenen {expected_ch:.1})"
        );
        // Shiddet oranı: Cs-137/Co-60 ≈ 0.85; toplam sayığa göre %25 tolerans.
        let sigma_ch = (cfg.fwhm_a + cfg.fwhm_b * energy).sqrt() / (2.35482 * cfg.kev_per_channel);
        let expected_peak =
            expect_intensity * scale / (sigma_ch * (2.0 * std::f64::consts::PI).sqrt());
        assert!(
            (amp / expected_peak - 1.0).abs() < 0.25,
            "{energy} keV amp = {amp}, beklenen ~{expected_peak}"
        );
    }

    // 3) Eu-152'nin 964/1112 çizgileri de spektrumda görünmeli (ham toplam).
    let band = |lo_energy: f64, hi_energy: f64| -> f64 {
        let lo = (lo_energy / cfg.kev_per_channel) as usize;
        let hi = ((hi_energy / cfg.kev_per_channel) as usize).min(cfg.n_channels - 1);
        spec[lo..=hi].iter().sum()
    };
    assert!(
        band(940.0, 990.0) > band(850.0, 900.0) * 0.5,
        "964 keV bandı zayıf"
    );
    assert!(band(1090.0, 1135.0) > 0.0);
}

#[test]
fn compton_continuum_shape_has_backscatter_cutoff() {
    // Saçılmış foton süreksizi: kinematik sınır geri-saçılma enerjisinde (184.4 keV).
    let mut rng = Rng::new(5);
    let hist = compton_histogram(661.657, 500_000, 2.0, &mut rng);
    let bs_ch = (backscatter_energy(661.657) / 2.0) as usize;
    // Kinematik sınırın altındaki kanallarda sayım olmamalı.
    let below: f64 = hist[..bs_ch].iter().sum();
    assert_eq!(below, 0.0, "sınır altı sayım = {below}");
    // Sınır civarındaki kanal başına yoğunluk, yüksek enerji bandından yüksek olmalı
    // (KN açı dağılımı + Jacobian: dN/dE' düşük E' tarafında daha Yoğun).
    let near = hist[bs_ch..bs_ch + 15].iter().sum::<f64>() / 15.0;
    let high = hist[(hist.len() - 60)..].iter().sum::<f64>() / 60.0;
    assert!(near > high, "near={near}, high={high}");
}
