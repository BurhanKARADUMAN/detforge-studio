//! `df-radiation` — radiation damage & ageing core for SiPMs (milestone E7).
//!
//! All damage quantities are expressed as a 1 MeV neutron equivalent fluence
//! `phi_eq` [n_eq/cm^2]:
//!
//! - [`niel`]: NIEL scaling factors per particle kind (neutron/proton/gamma/electron).
//! - [`damage`]: SiPM damage model — dark-current increase
//!   `ΔI_dark = α(T, t_anneal)·Φ_eq·V_eff`, DCR growth, `ΔV_bd`, gain/PDE change.
//! - [`annealing`]: thermally activated annealing (Moll/Hamburg-style,
//!   Arrhenius `τ(T) = τ0·exp(Ea/(kB·T))`) and time-dependent damage profiles.
//! - [`scintillator`]: scintillator crystal darkening & ageing —
//!   dose-dependent induced absorption `Δμ_ind(λ, D, t)`, light-yield loss
//!   `LY(D)/LY_0`, dual-exponential thermal/optical recovery, and binding
//!   into `df-optics` (E4) aged media for LOD-0 energy/timing resolution.
//!
//! Policy: no panics. Every public function validates its inputs and returns
//! `Err(String)` on invalid values (NaN/inf/negative where unphysical).
//! Coefficients that this project has not measured yet default to `0.0` and are
//! documented as ÖLÇÜLMEDİ (NOT MEASURED); they must be filled from irradiation
//! campaigns / calibration.

pub mod annealing;
pub mod damage;
pub mod niel;
pub mod scintillator;
