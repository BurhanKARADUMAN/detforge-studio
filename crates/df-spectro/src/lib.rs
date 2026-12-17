//! `df-spectro` — İleri Spektroskopi & İzotop Tanıma çekirdeği.
//!
//! - `smooth`: Savitzky-Golay süzgeci (2. türev) + Mariscotti tarzı pik bulma
//! - `hypermet`: asimetrik Gauss-kuyruk (Hypermet) modeli ve çoklu pik fit'i
//! - `fit`: genel Levenberg-Marquardt en küçük kareler + kovaryans/belirsizlik
//! - `compton`: Compton kenarı, geri saçılma (backscatter) ve KN süreksiz modeli
//! - `calibrate`: doğrusal olmayan enerji kalibrasyonu (kuadratik) + FWHM²(E) kalibrasyonu
//! - `uncertainty`: belirsizlik yayılımı (Hessian tersi, lineer propagasyon, Poisson σ)
//! - `synthetic`: Co-60 + Cs-137 + Eu-152 çakışan pikler için sentetik spectrum üretimi
//! - `library`: otomatik izotop kütüphanesi + Bayesian olasılıksal tanıma
//! - `n4242`: ANSI N42.42 tarzı XML içe/dışa aktarma (minimal alt küme)
//! - `dose`: ortam doz eşdeğeri H*(10) hızı
//! - `mda`: Currie MDA raporu
//!
//! Çekirdek yalnız `df-core::Rng` kullanır (deterministik, yeniden üretilebilir).
//! Sayısal değerler (γ çizgi enerjileri/shiddetleri) literatür tahminidir; testler
//! iç tutarlılığı doğrular, referans ölçüm iddiası yoktur.

pub mod calibrate;
pub mod compton;
pub mod dose;
pub mod fit;
pub mod hypermet;
pub mod library;
pub mod mda;
pub mod n4242;
pub mod smooth;
pub mod synthetic;
pub mod uncertainty;

#[cfg(test)]
mod tests;

pub use calibrate::{
    channel_from_energy, energy_from_channel, energy_uncertainty, fit_energy_calibration,
    fit_fwhm_calibration, fwhm_at, fwhm_to_sigma, EnergyCalibration, FwhmCalibration,
};
#[allow(deprecated)]
pub use compton::{
    backscatter_energy, compton_edge_energy, compton_histogram, klein_nishina_differential,
    sample_compton_cos_theta, sample_scattered_energies, scattered_photon_energy,
    KEV_ELECTRON_REST, MEV_ELECTRON_REST,
};
pub use dose::{
    ambient_dose_rate_h10, h10_coefficient, library_coefficient_table, AmbientDoseItem,
    AmbientDoseRate,
};
pub use fit::{fit_model, FitOutcome};
pub use hypermet::{fit_multipeak, hypermet_value, sum_peaks_model, HypermetPeak};
pub use library::{
    false_alarm, find_isotope, identify, IdentifyOptions, IsotopeIdentification, IsotopeSpec,
    ObservedPeak, LIBRARY,
};
pub use mda::{currie_lc, currie_ld, currie_ld_paired, currie_mda, MdaLineInput, MdaLineResult};
pub use n4242::{export_n4242, import_n4242, N4242Document, N4242Identification, N4242Line};
pub use smooth::{
    apply_filter, estimate_fwhm, find_peaks, savgol_coeffs, second_derivative, PeakCandidate,
};
pub use synthetic::{synth_spectrum, LineSpec, SynthConfig, CO60_LINES, CS137_LINES, EU152_LINES};
pub use uncertainty::{covariance_from_hessian, poisson_sigma, propagate_variance};
