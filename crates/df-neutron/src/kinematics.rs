//! Elasik saçılma kinematiği (nötron–proton, eş kütük ağırlıklı) ve geri
//! tepme (backscattering) proton spektrumu.

/// For an elastic scattering of a neutron with energy `e_in` (MeV) off a target
/// that is initially at rest, with scattering cosine `cos_theta` (in [-1, 1]),
/// the outgoing energies (equal masses) are:
/// - neutron: E_neutron = e_in * (1 + cos_theta) / 2
/// - target (proton): E_proton = e_in - E_neutron = e_in * (1 - cos_theta) / 2
///
/// Energy conservation: E_neutron + E_proton = e_in.
/// Inverse relation: cos_theta = 2 * E_neutron / e_in - 1.
pub fn elastic_scattering_energies(e_in: f64, cos_theta: f64) -> (f64, f64) {
    let e_neutron = e_in * (1.0 + cos_theta) / 2.0;
    (e_neutron, e_in - e_neutron)
}

/// Inverse of [`elastic_scattering_energies`]: scattering cosine from the
/// outgoing neutron energy.
pub fn elastic_scattering_cosine(e_in: f64, e_neutron: f64) -> f64 {
    2.0 * e_neutron / e_in - 1.0
}

/// Energy of the recoiling target (proton) for a given scattering cosine.
pub fn target_energy(e_in: f64, cos_theta: f64) -> f64 {
    e_in * (1.0 - cos_theta) / 2.0
}

/// True for scattering angles beyond 90 degrees (backscattering).
pub fn is_backscatter(cos_theta: f64) -> bool {
    cos_theta < 0.0
}

/// Proton energy for a backscattered event (cos_theta < 0). The spectrum
/// runs from E/2 (theta = 90 deg) to E (theta = 180 deg).
pub fn backscattered_proton_energy(e_in: f64, cos_theta: f64) -> f64 {
    target_energy(e_in, cos_theta)
}
