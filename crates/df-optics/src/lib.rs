//! `df-optics` - LOD-1.5 Optic Ray-Tracing Engine
//!
//! Fast, GPU-free 3D optical photon tracking without Geant4:
//! - Multiple media (crystal/reflector/grease/window/SiPM)
//! - Surface models: Polished, Ground (UNIFIED), Lambertian (PTFE), ESR (Vikuiti), LUT-Davis
//! - Fresnel reflection/refraction + TIR
//! - Absorption length, Rayleigh scattering
//! - Spectral sampling (LYSO, BGO, NaI(Tl), EJ-200)
//! - Deterministic `df_core::Rng` for reproducibility

pub mod geometry;
pub mod medium;
pub mod photon;
pub mod sim;
pub mod surface;

pub use geometry::{GeometryContext, Intersection};
pub use medium::{
    absorption_length, common_media, peak_wavelength_nm, rayleigh_cross_section, Medium, MediumType,
};
pub use photon::{Photon, PhotonStatus};
pub use sim::{simulate, SimRequest, SimResult, Track, TrackStatus};
pub use surface::{SurfaceConfig, SurfaceFinish, SurfaceInteraction};

#[cfg(test)]
mod tests;
