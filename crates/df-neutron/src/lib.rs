//! `df-neutron` — Nötron Taşınımı & PSD çekirdeği.
//!
//! - Hızlı/termal nötron yavaşlaması: HDPE/su/grafit moderatörlerle çok gruplu difüzyon
//! - Elasik saçılma kinematiği (eş kütük ağırlıklı) ve geri tepme proton spektrumu
//! - Yakalama: ^3He, ^6Li, ^10B, CLYC, EJ-309
//! - Deterministik `df_core::Rng` ile yeniden üretilebilir simülasyon
//! - PSD (Darbe Şekli Ayırımı) ve nötron-gamma karışık alan ayırıcı
//!
//! Nuclear veri değerleri literatür'e yakın tahminelerdir; testler bu sabitlerin
//! iç tutarlılığı (birim dönüşümleri, varyant seçimi, izotropi) doğrular.

pub mod field;
pub mod kinematics;
pub mod moderation;
pub mod nuclear;
pub mod psd;
pub mod simulation;

#[cfg(test)]
mod tests;

pub use field::{separate, FieldEvent, FieldSource};
pub use kinematics::{
    backscattered_proton_energy, elastic_scattering_cosine, elastic_scattering_energies,
    is_backscatter,
};
pub use moderation::{
    bonner_sphere_peak_energy_mev, bonner_sphere_response, diffusion_length, fermi_age,
    fermi_age_for_moderators, total_sigma_tr, total_thickness, BONNER_DIAMETERS_IN,
};
pub use nuclear::{capture_probability, capture_reaction, capture_sigma_cm2};
pub use psd::{
    analyze_pulse, baseline_subtract, cfd_zero_crossing_time, charge_comparison_window,
    pulse_loads, pulse_value_at, separation_fom, source_params, synthetic_trace, trace_len,
    PulseLoad, PulseShapeMetrics, PulseShapeParams, CFD_FRACTION, CLYC_PARAMS, EJ309_PARAMS,
};
pub use simulation::{
    sample_cos_theta, simulate_backscattered_proton_energies, simulate_scattering_energies,
};
