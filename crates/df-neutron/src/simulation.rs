//! Deterministic simulation sampling with the deterministic `df_core::Rng`.
//!
//! Elastic scattering is isotropic in the center-of-mass frame, so the
//! scattering cosine is uniform in [-1, 1].

use df_core::Rng;

use crate::kinematics::{backscattered_proton_energy, is_backscatter};

/// Next uniform scattering cosine in [-1, 1].
pub fn next_cos_theta(rng: &mut Rng) -> f64 {
    2.0 * rng.next_f64() - 1.0
}

/// Sample `n` isotropic scattering cosines in [-1, 1].
pub fn sample_cos_theta(n: usize, rng: &mut Rng) -> Vec<f64> {
    (0..n).map(|_| next_cos_theta(rng)).collect()
}

/// Evolve a neutron energy through `n` isotropic elastic scatterings
/// (equal masses): E_next = E * (1 + cos_theta) / 2.
pub fn simulate_scattering_energies(e_in: f64, n: usize, rng: &mut Rng) -> Vec<f64> {
    let mut e = e_in;
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let c = next_cos_theta(rng);
        e = e * (1.0 + c) / 2.0;
        out.push(e);
    }
    out
}

/// Energies of the protons from backscattered events (cos_theta < 0) in the
/// same `n` scatterings; each such proton carries E_p = E * (1 - cos_theta) / 2.
pub fn simulate_backscattered_proton_energies(e_in: f64, n: usize, rng: &mut Rng) -> Vec<f64> {
    let mut e = e_in;
    let mut out = Vec::new();
    for _ in 0..n {
        let c = next_cos_theta(rng);
        if is_backscatter(c) {
            out.push(backscattered_proton_energy(e, c));
        }
        e = e * (1.0 + c) / 2.0;
    }
    out
}
