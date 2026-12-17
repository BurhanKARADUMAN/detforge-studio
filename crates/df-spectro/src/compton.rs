//! Compton saçılma kinematiği: kenar enerjisi, geri saçılma (backscatter)
//! ve Klein-Nishina differential kesitinden süreksiz spectrum örnekleme.

use df_core::Rng;

/// Elektron dinlenme enerjisi (keV).
pub const KEV_ELECTRON_REST: f64 = 510.998_95;

/// Geriye dönük uyumluluk için eski ad (değer keV cinsindendir).
#[deprecated(note = "use KEV_ELECTRON_REST; value is in keV")]
pub const MEV_ELECTRON_REST: f64 = KEV_ELECTRON_REST;

/// Compton kenarı: 180° saçılmda elektronun aldığı maksimum enerji.
///
/// `E_edge = E·2α/(1+2α)`, α = E/511 keV.
pub fn compton_edge_energy(e_gamma: f64) -> f64 {
    let alpha = e_gamma / KEV_ELECTRON_REST;
    e_gamma * (2.0 * alpha / (1.0 + 2.0 * alpha))
}

/// Geri saçılma (backscatter) foton enerjisi: 180° saçılmda fotonun
/// kaçış sonrası enerjisi. `E_bs = E/(1+2α)`.
pub fn backscatter_energy(e_gamma: f64) -> f64 {
    let alpha = e_gamma / KEV_ELECTRON_REST;
    e_gamma / (1.0 + 2.0 * alpha)
}

/// Saçılma sonrası foton enerjisi: `E' = E/(1+α(1-cosθ))`.
pub fn scattered_photon_energy(e_gamma: f64, cos_theta: f64) -> f64 {
    let alpha = e_gamma / KEV_ELECTRON_REST;
    e_gamma / (1.0 + alpha * (1.0 - cos_theta))
}

/// Klein-Nishina differential kesiti `dσ/dΩ` (birim: `r_e²` ile orantılı,
/// açıda bağımsız sabit ölçek atlanır).
///
/// `dσ/dΩ ∝ (E'/E)²·(E'/E + E/E' - sin²θ)`.
pub fn klein_nishina_differential(e_gamma: f64, cos_theta: f64) -> f64 {
    let e_prime = scattered_photon_energy(e_gamma, cos_theta);
    let u = e_prime / e_gamma;
    let sin2 = 1.0 - cos_theta * cos_theta;
    u * u * (u + 1.0 / u - sin2)
}

/// Klein-Nishina açısına göre örneklenen `cosθ`.
///
/// Düşük/orta enerjilerde (`α <= 10`, yani `E <= 5.1 MeV`) doğrudan `cosθ`
/// kabul-ret örneklemesi, yüksek enerjilerde (`α > 10`) ise `ε = E'/E`
/// değişkeninde tam Butcher-Messel / Geant4 önem örneklemesi kullanır;
/// böylece tüm enerjilerde (`1 eV`–`10¹⁵ eV`) sabit `O(1)` sürede çalışır.
pub fn sample_compton_cos_theta(e_gamma: f64, rng: &mut Rng) -> f64 {
    assert!(e_gamma.is_finite() && e_gamma > 0.0);
    let alpha = e_gamma / KEV_ELECTRON_REST;
    if alpha <= 10.0 {
        let envelope = klein_nishina_differential(e_gamma, 1.0);
        loop {
            let c = 2.0 * rng.next_f64() - 1.0;
            let f = klein_nishina_differential(e_gamma, c);
            if rng.next_f64() * envelope <= f {
                return c;
            }
        }
    }
    let eps0 = 1.0 / (1.0 + 2.0 * alpha);
    let a1 = (1.0 + 2.0 * alpha).ln();
    let a2 = 0.5 * (1.0 - eps0 * eps0);
    let p1 = a1 / (a1 + a2);
    loop {
        let eps = if rng.next_f64() < p1 {
            (-a1 * rng.next_f64()).exp()
        } else {
            (eps0 * eps0 + (1.0 - eps0 * eps0) * rng.next_f64()).sqrt()
        };
        let t = ((1.0 - eps) / (alpha * eps)).clamp(0.0, 2.0);
        let sin2 = (t * (2.0 - t)).max(0.0);
        let g = 1.0 - (eps * sin2) / (1.0 + eps * eps);
        if rng.next_f64() <= g {
            return (1.0 - t).clamp(-1.0, 1.0);
        }
    }
}

/// `n` adet tek saçılma sonrası foton enerjisi örneği.
pub fn sample_scattered_energies(e_gamma: f64, n: usize, rng: &mut Rng) -> Vec<f64> {
    (0..n)
        .map(|_| {
            let c = sample_compton_cos_theta(e_gamma, rng);
            scattered_photon_energy(e_gamma, c)
        })
        .collect()
}

/// Tek saçılma **saçılan foton** enerjisi histogramı (kanal genişliği `bin_width`).
///
/// Dönen vektör `[0, E_gamma/bin_width)` kanallarındaki sayımlardır;
/// histogram `[E_bs, E_gamma]` aralığındaki saçılmış foton enerjilerini
/// (`E' = E_gamma / (1 + α(1 - cosθ))`) içerir (alt kinematik sınır geri-saçılma
/// enerjisi `E_bs`, üst sınır ise `E_gamma` değeridir).
pub fn compton_histogram(e_gamma: f64, n_events: usize, bin_width: f64, rng: &mut Rng) -> Vec<f64> {
    assert!(bin_width > 0.0);
    let n_bins = (e_gamma / bin_width).ceil() as usize;
    let mut hist = vec![0.0; n_bins.max(1)];
    for e in sample_scattered_energies(e_gamma, n_events, rng) {
        let b = (e / bin_width) as usize;
        if b < hist.len() {
            hist[b] += 1.0;
        }
    }
    hist
}
