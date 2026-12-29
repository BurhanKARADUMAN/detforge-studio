//! `df-optics` - LOD-1.5 Optic Ray-Tracing Engine
//!
//! Fast, GPU-free 3D optical photon tracking without Geant4:
//! - Multiple media (crystal/reflector/grease/window/SiPM)
//! - Surface models: Polished, Ground (UNIFIED), Lambertian (PTFE), ESR (Vikuiti),
//!   Analytic Angular LUT, and authentic Geant4 RealSurface 2.2 DAVIS LUT (LSO/LYSO)
//! - Fresnel reflection/refraction + TIR
//! - Absorption length, Rayleigh scattering
//! - Spectral sampling (LYSO, BGO, NaI(Tl), EJ-200)
//! - Deterministic `df_core::Rng` for reproducibility

pub mod cherenkov;
pub mod geometry;
pub mod medium;
pub mod photon;
pub mod realsurface;
pub mod sim;
pub mod surface;

pub use cherenkov::{
    cherenkov_cone_cos, cherenkov_threshold_beta, cherenkov_threshold_kev, compton_recoil_kev,
    electron_beta, frank_tamm_analytic_constant_n, frank_tamm_d2n_dx_dlambda, frank_tamm_dn_dx,
    gamma_photoelectron_kev, is_above_threshold, sample_cherenkov_direction, CherenkovPhoton,
    CherenkovRadiator, CherenkovYieldSpectrum, DispersionModel, ElementFraction,
    DEFAULT_BGO_LAMBDA_MAX_NM, DEFAULT_BGO_LAMBDA_MIN_NM, DEFAULT_LYSO_LAMBDA_MAX_NM,
    DEFAULT_LYSO_LAMBDA_MIN_NM, ELECTRON_REST_MASS_KEV, FINE_STRUCTURE_ALPHA,
};
pub use geometry::{GeometryContext, Intersection};
pub use medium::{
    absorption_length, common_media, peak_wavelength_nm, rayleigh_cross_section, Medium, MediumType,
};
pub use photon::{Photon, PhotonStatus};
pub use realsurface::{
    canonical_realsurface_name, resolve_realsurface_dir, RealSurfaceDavisLut, REALSURFACE_SURFACES,
};
pub use sim::{
    simulate, simulate_checked, simulate_extended, simulate_with_options, ExtendedResult,
    SensorWindow, SimExtras, SimOptions, SimRequest, SimResult, Track, TrackStatus,
};
pub use surface::{ContactWrap, SurfaceConfig, SurfaceFinish, SurfaceInteraction, TeflonWrap};

#[cfg(test)]
mod tests;
