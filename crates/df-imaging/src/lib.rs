//! `df-imaging` — imaging & tomography core for DetForge.
//!
//! Provides:
//! - analytic parallel-beam filtered back-projection (FBP) in 2D and 3D
//!   (Ram-Lak, Shepp-Logan and Hann reconstruction filters),
//! - iterative transmission/emission reconstruction (MLEM, OSEM),
//! - a Shepp-Logan phantom generator (2D and 3D),
//! - image-quality metrics (PSNR, SSIM).
//!
//! All public entry points validate their inputs and return `Result`;
//! they never panic on bad shapes or NaN values.

pub mod compton;
pub mod fbp;
pub mod geometry;
pub mod iterative;
pub mod metrics;
pub mod muon_tomography;
pub mod phantom;
pub mod rng;

pub use compton::{
    compton_cone_backprojection, compton_cone_lm_mlem, compton_scatter_angle_rad,
    cone_angle_sigma_rad, doppler_broadening_sigma_kev, ComptonConeReport, ComptonConeRequest,
    ComptonEvent, ELECTRON_REST_ENERGY_KEV,
};
pub use fbp::{fbp2d, fbp3d, FilterKind};
pub use geometry::{
    forward_project_2d, system_matrix_dense, system_matrix_sparse, ParallelBeamGeometry,
    SparseSystemMatrix,
};
pub use iterative::{iterative_reconstruct, IterativeMethod, IterativeReport, IterativeRequest};
pub use metrics::{psnr, ssim};
pub use muon_tomography::{
    highland_theta0_rad, muon_scattering_tomography, poca_vertex, MuonTomographyReport,
    MuonTomographyRequest, MuonTrack,
};
pub use phantom::{shepp_logan_2d, shepp_logan_3d};
pub use rng::Rng;
