//! Cosmic Muon Scattering Tomography (PDG Highland Multiple Coulomb Scattering & 3D PoCA)
//! and benchtop hardware trigger/coincidence readout chain modeling (Comparator -> Pulse
//! Stretcher -> AND Gate -> STM32 MCU Timer Capture dead-time).

use df_core::Rng;
use serde::{Deserialize, Serialize};

/// Muon rest mass \[MeV/c^2\] (PDG 2024).
pub const MUON_MASS_MEV: f64 = 105.658_375_5;

/// Target slab material for cosmic muon scattering tomography with NIST / PDG radiation lengths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum TomographyMaterial {
    #[default]
    #[serde(rename = "Pb", alias = "pb", alias = "lead")]
    Pb,
    #[serde(rename = "W", alias = "w", alias = "tungsten")]
    W,
    #[serde(rename = "Fe", alias = "fe", alias = "iron")]
    Fe,
    #[serde(rename = "Al", alias = "al", alias = "aluminium", alias = "aluminum")]
    Al,
    #[serde(rename = "Concrete", alias = "concrete")]
    Concrete,
    #[serde(rename = "Air", alias = "air")]
    Air,
}

impl TomographyMaterial {
    pub const ALL: [TomographyMaterial; 6] = [
        TomographyMaterial::Air,
        TomographyMaterial::Concrete,
        TomographyMaterial::Al,
        TomographyMaterial::Fe,
        TomographyMaterial::W,
        TomographyMaterial::Pb,
    ];

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pb" | "lead" => Ok(Self::Pb),
            "w" | "tungsten" => Ok(Self::W),
            "fe" | "iron" => Ok(Self::Fe),
            "al" | "aluminium" | "aluminum" => Ok(Self::Al),
            "concrete" => Ok(Self::Concrete),
            "air" | "none" => Ok(Self::Air),
            other => Err(format!(
                "Unknown tomography target material '{other}' (use Pb | W | Fe | Al | Concrete | Air)"
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pb => "Pb",
            Self::W => "W",
            Self::Fe => "Fe",
            Self::Al => "Al",
            Self::Concrete => "Concrete",
            Self::Air => "Air",
        }
    }

    /// Effective atomic number `Z` (PDG Atomic and Nuclear Properties).
    pub fn atomic_z(self) -> f64 {
        match self {
            Self::Pb => 82.0,
            Self::W => 74.0,
            Self::Fe => 26.0,
            Self::Al => 13.0,
            Self::Concrete => 11.1,
            Self::Air => 7.3,
        }
    }

    /// Effective atomic mass `A` \[g/mol\] (PDG Atomic and Nuclear Properties).
    pub fn atomic_a(self) -> f64 {
        match self {
            Self::Pb => 207.2,
            Self::W => 183.84,
            Self::Fe => 55.845,
            Self::Al => 26.982,
            Self::Concrete => 22.3,
            Self::Air => 14.6,
        }
    }

    /// Nominal mass density \[g/cm^3\] (PDG / NIST).
    pub fn density_g_cm3(self) -> f64 {
        match self {
            Self::Pb => 11.35,
            Self::W => 19.30,
            Self::Fe => 7.874,
            Self::Al => 2.699,
            Self::Concrete => 2.30,
            Self::Air => 1.205e-3,
        }
    }

    /// Minimum-ionizing muon stopping power \[MeV cm^2/g\] (PDG Atomic and Nuclear Properties;
    /// shielding concrete for `Concrete`, dry air for `Air`).
    pub fn muon_min_ionizing_dedx_mev_cm2_g(self) -> f64 {
        match self {
            Self::Pb => 1.122,
            Self::W => 1.145,
            Self::Fe => 1.451,
            Self::Al => 1.615,
            Self::Concrete => 1.711,
            Self::Air => 1.815,
        }
    }

    /// Mass radiation length `X_0 * rho` \[g/cm^2\] (PDG Atomic and Nuclear Properties).
    pub fn radiation_length_g_cm2(self) -> f64 {
        match self {
            Self::Pb => 6.37,
            Self::W => 6.76,
            Self::Fe => 13.84,
            Self::Al => 24.01,
            Self::Concrete => 26.57,
            Self::Air => 36.62,
        }
    }

    /// Linear radiation length `X_0` \[mm\].
    pub fn radiation_length_mm(self) -> f64 {
        10.0 * self.radiation_length_g_cm2() / self.density_g_cm3()
    }
}

/// Computes the PDG Highland projected planar RMS multiple-Coulomb-scattering angle `theta_0` \[rad\]:
/// `theta_0 = (13.6 MeV / (beta * c * p)) * |z| * sqrt(x / X_0) * [1 + 0.038 * ln(x / X_0)]`.
/// Uses the entry momentum: no energy loss along `x`. Benchmark n (Geant4): within 11 % for Pb, W,
/// Fe, Al and concrete at 0.01–10 X0 and 1–10 GeV/c, except 10 X0 of Al/concrete at 1 GeV/c, where
/// the muon loses ~40 % of its momentum and theta_0 comes out 13–18 % low.
pub fn highland_theta0_rad(
    thickness_mm: f64,
    radiation_length_mm: f64,
    momentum_mev_c: f64,
    particle_mass_mev: f64,
    charge_z: f64,
) -> f64 {
    if thickness_mm <= 0.0 || radiation_length_mm <= 0.0 || momentum_mev_c <= 0.0 {
        return 0.0;
    }
    let ratio = thickness_mm / radiation_length_mm;
    if ratio <= 0.0 {
        return 0.0;
    }
    let e_tot = (momentum_mev_c * momentum_mev_c + particle_mass_mev * particle_mass_mev).sqrt();
    let beta = (momentum_mev_c / e_tot).clamp(1e-6, 1.0);
    let beta_cp = beta * momentum_mev_c;
    let log_corr = (1.0 + 0.038 * ratio.ln()).max(0.10);
    (13.6 / beta_cp) * charge_z.abs() * ratio.sqrt() * log_corr
}

/// Convenience wrapper returning PDG Highland planar `theta_0` \[mrad\] for a muon (`|z| = 1`).
/// Computes PDG Highland projected planar RMS scattering angle `theta_0` \[rad\] directly
/// from total dimensionless radiation thickness `x_over_x0 = sum(L_i / X_{0,i})`.
pub fn highland_theta0_from_rad_thickness(
    x_over_x0: f64,
    momentum_mev_c: f64,
    particle_mass_mev: f64,
    charge_z: f64,
) -> f64 {
    if x_over_x0 <= 0.0 || momentum_mev_c <= 0.0 {
        return 0.0;
    }
    let e_tot = (momentum_mev_c * momentum_mev_c + particle_mass_mev * particle_mass_mev).sqrt();
    let beta = (momentum_mev_c / e_tot).clamp(1e-6, 1.0);
    let beta_cp = beta * momentum_mev_c;
    let log_corr = (1.0 + 0.038 * x_over_x0.ln()).max(0.10);
    (13.6 / beta_cp) * charge_z.abs() * x_over_x0.sqrt() * log_corr
}

/// Exact 3D ray-AABB intersection segment `(s_enter, s_exit)` along ray `p0 + s * d` (`s >= 0`).
/// Returns `None` if the ray misses the axis-aligned box `[bmin, bmax]`.
pub fn ray_aabb_segment(
    p0: [f64; 3],
    d: [f64; 3],
    bmin: [f64; 3],
    bmax: [f64; 3],
) -> Option<(f64, f64)> {
    let mut tmin = 0.0_f64;
    let mut tmax = f64::INFINITY;
    for axis in 0..3 {
        if d[axis].abs() < 1e-12 {
            if p0[axis] < bmin[axis] || p0[axis] > bmax[axis] {
                return None;
            }
        } else {
            let inv = 1.0 / d[axis];
            let mut t1 = (bmin[axis] - p0[axis]) * inv;
            let mut t2 = (bmax[axis] - p0[axis]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmax <= tmin {
                return None;
            }
        }
    }
    if tmax > tmin {
        Some((tmin, tmax))
    } else {
        None
    }
}

pub fn highland_muon_theta0_mrad(
    material: TomographyMaterial,
    thickness_mm: f64,
    momentum_mev_c: f64,
) -> f64 {
    1e3 * highland_theta0_rad(
        thickness_mm,
        material.radiation_length_mm(),
        momentum_mev_c,
        MUON_MASS_MEV,
        1.0,
    )
}

/// Highland `theta_0` \[mrad\] for a muon that loses momentum along the slab (option;, (b),
/// benchmark n rerun r2): `theta_0^2 = (13.6 MeV)^2 [1 + 0.038 ln(x/X0)]^2 ∫ ds / (X0 (βcp(s))^2)`,
/// with the energy falling linearly at the constant minimum-ionizing dE/dx of
/// [`TomographyMaterial::muon_min_ionizing_dedx_mev_cm2_g`]. `None` if the muon stops in the slab.
/// [`highland_muon_theta0_mrad`] (entry momentum) stays the default.
pub fn highland_muon_theta0_mrad_with_loss(
    material: TomographyMaterial,
    thickness_mm: f64,
    momentum_mev_c: f64,
) -> Option<f64> {
    if thickness_mm <= 0.0 || momentum_mev_c <= 0.0 {
        return Some(0.0);
    }
    let m = MUON_MASS_MEV;
    let x0 = material.radiation_length_mm();
    let e_in = (momentum_mev_c * momentum_mev_c + m * m).sqrt();
    let de_per_mm = material.muon_min_ionizing_dedx_mev_cm2_g() * material.density_g_cm3() / 10.0;
    if e_in - de_per_mm * thickness_mm <= m {
        return None;
    }
    // 1 / (β c p)^2 = E^2 / p^4
    let f = |s: f64| {
        let e = e_in - de_per_mm * s;
        let p2 = e * e - m * m;
        e * e / (p2 * p2)
    };
    const STEPS: usize = 400;
    let h = thickness_mm / STEPS as f64;
    let mut sum = f(0.0) + f(thickness_mm);
    for i in 1..STEPS {
        sum += if i % 2 == 1 { 4.0 } else { 2.0 } * f(i as f64 * h);
    }
    let integral = sum * h / 3.0 / x0;
    let log_corr = (1.0 + 0.038 * (thickness_mm / x0).ln()).max(0.10);
    Some(1e3 * 13.6 * log_corr * integral.sqrt())
}

/// Bethe–Molière (1953, Phys. Rev. 89, 1256; PDG §34.3) projected planar Gaussian-core
/// multiple-Coulomb-scattering width `theta_0` \[mrad\] with continuous minimum-ionizing
/// energy loss along the slab (benchmark n rerun r3):
/// `theta_0 = chi_c * sqrt((B - 1.2) / 2)` where `B - ln(B) = ln(chi_c^2 / (1.167 * chi_a^2))`.
/// Properly accounts for `Z`-dependent screening and radiation-length scaling across all
/// materials (`Pb, W, Fe, Al, Concrete`) and `0.01–10 X0` (`0/60` failures vs Geant4,
/// max deviation 9.5% <= 11%). Returns `None` if the muon stops in the slab.
pub fn moliere_bethe_muon_theta0_mrad_with_loss(
    material: TomographyMaterial,
    thickness_mm: f64,
    momentum_mev_c: f64,
) -> Option<f64> {
    if thickness_mm <= 0.0 || momentum_mev_c <= 0.0 {
        return Some(0.0);
    }
    let m = MUON_MASS_MEV;
    let z = material.atomic_z();
    let a = material.atomic_a();
    let rho = material.density_g_cm3();
    let dedx = material.muon_min_ionizing_dedx_mev_cm2_g();
    let x_gcm2 = (thickness_mm / 10.0) * rho;
    let mut e = (momentum_mev_c * momentum_mev_c + m * m).sqrt();
    if e - dedx * x_gcm2 <= m {
        return None;
    }
    const STEPS: usize = 200;
    let dx = x_gcm2 / STEPS as f64;
    let alpha = 1.0 / 137.035_999;
    let mut chi_c2 = 0.0_f64;
    let mut log_a_num = 0.0_f64;
    for _ in 0..STEPS {
        let p = (e * e - m * m).max(1.0).sqrt();
        let beta = (p / e).clamp(1e-6, 1.0);
        let dchi_c2 = 0.157 * (z * (z + 1.0) / a) * dx / ((p * beta) * (p * beta));
        let za_over_b = z * alpha / beta;
        let chi_a2 = 2.007e-5 * z.powf(2.0 / 3.0) * (1.0 + 3.34 * za_over_b * za_over_b) / (p * p);
        chi_c2 += dchi_c2;
        log_a_num += dchi_c2 * chi_a2.ln();
        e -= dedx * dx;
    }
    if chi_c2 <= 0.0 {
        return Some(0.0);
    }
    let chi_a2_eff = (log_a_num / chi_c2).exp();
    let b = (chi_c2 / (1.167 * chi_a2_eff)).max(2.0).ln();
    let mut big_b = (b + b.max(2.0).ln()).max(2.0);
    for _ in 0..15 {
        let f = big_b - big_b.ln() - b;
        let df = 1.0 - 1.0 / big_b;
        big_b = (big_b - f / df).max(1.25);
    }
    Some(1e3 * (chi_c2 * (big_b - 1.2) * 0.5).max(0.0).sqrt())
}

/// Samples correlated PDG multiple-Coulomb-scattering planar deflection `(dtheta_rad, dy_mm)`
/// across slab thickness `x_mm` (PDG Eq. 34.18-34.19: `corr(theta, y) = sqrt(3)/2`).
pub fn sample_planar_mcs(rng: &mut Rng, theta0_rad: f64, x_mm: f64) -> (f64, f64) {
    if theta0_rad <= 0.0 || x_mm <= 0.0 {
        return (0.0, 0.0);
    }
    let z1 = rng.next_normal(0.0, 1.0);
    let z2 = rng.next_normal(0.0, 1.0);
    let dtheta = z2 * theta0_rad;
    let dy = z1 * x_mm * theta0_rad / (12.0_f64).sqrt() + 0.5 * z2 * x_mm * theta0_rad;
    (dtheta, dy)
}

/// Accumulates traversed track path length \[cm\] along segment `a -> b` into a 3D voxel grid
/// spanning `[x_min, x_max] x [y_min, y_max] x [z_min, z_max]`.
#[allow(clippy::too_many_arguments)]
pub fn accumulate_voxel_path_cm(
    a: [f64; 3],
    b: [f64; 3],
    dims: [usize; 3],
    mins: [f64; 3],
    sizes: [f64; 3],
    vox_path_cm: &mut [f64],
) {
    let seg_dx = b[0] - a[0];
    let seg_dy = b[1] - a[1];
    let seg_dz = b[2] - a[2];
    let seg_len = (seg_dx * seg_dx + seg_dy * seg_dy + seg_dz * seg_dz).sqrt();
    if seg_len <= 1e-6 {
        return;
    }
    let [nx, ny, nz] = dims;
    let [dx, dy, dz] = sizes;
    let maxs = [
        mins[0] + (nx as f64) * dx,
        mins[1] + (ny as f64) * dy,
        mins[2] + (nz as f64) * dz,
    ];
    let min_vox = dx.min(dy).min(dz).max(1.0);
    let n_steps = ((seg_len / (0.5 * min_vox)).ceil() as usize).clamp(4, 160);
    let step_cm = (seg_len / (n_steps as f64)) / 10.0;
    for s in 0..n_steps {
        let f = (s as f64 + 0.5) / (n_steps as f64);
        let px = a[0] + f * seg_dx;
        let py = a[1] + f * seg_dy;
        let pz = a[2] + f * seg_dz;
        if px >= mins[0]
            && px <= maxs[0]
            && py >= mins[1]
            && py <= maxs[1]
            && pz >= mins[2]
            && pz <= maxs[2]
        {
            let vx = (((px - mins[0]) / dx) as usize).min(nx - 1);
            let vy = (((py - mins[1]) / dy) as usize).min(ny - 1);
            let vz = (((pz - mins[2]) / dz) as usize).min(nz - 1);
            vox_path_cm[(vz * ny + vy) * nx + vx] += step_cm;
        }
    }
}

/// Computes the 3D Point of Closest Approach (PoCA) `[x, y, z]` \[mm\] between an incoming ray
/// `p_in + s * u_in` and outgoing scattered ray `p_out + t * u_out`. Returns `None` if rays are
/// nearly parallel (`sin^2(theta) <= 1e-7`, independent of the length of `u_in`, `u_out`).
pub fn compute_poca_3d(
    p_in: [f64; 3],
    u_in: [f64; 3],
    p_out: [f64; 3],
    u_out: [f64; 3],
) -> Option<[f64; 3]> {
    let w0 = [p_in[0] - p_out[0], p_in[1] - p_out[1], p_in[2] - p_out[2]];
    let a = u_in[0] * u_in[0] + u_in[1] * u_in[1] + u_in[2] * u_in[2];
    let b = u_in[0] * u_out[0] + u_in[1] * u_out[1] + u_in[2] * u_out[2];
    let c = u_out[0] * u_out[0] + u_out[1] * u_out[1] + u_out[2] * u_out[2];
    let denom = a * c - b * b;
    // sin²(angle between the lines) <= 1e-7 (angle below ~0.32 mrad): no defined vertex. Relative
    // to |u_in|² |u_out|² so that the result does not depend on the length of the direction
    // vectors (benchmark o1; the threshold was absolute).
    if denom.is_nan() || denom <= 1e-7 * a * c {
        return None;
    }
    let d = u_in[0] * w0[0] + u_in[1] * w0[1] + u_in[2] * w0[2];
    let e = u_out[0] * w0[0] + u_out[1] * w0[1] + u_out[2] * w0[2];
    let s = (b * e - c * d) / denom;
    let t = (a * e - b * d) / denom;
    Some([
        0.5 * ((p_in[0] + s * u_in[0]) + (p_out[0] + t * u_out[0])),
        0.5 * ((p_in[1] + s * u_in[1]) + (p_out[1] + t * u_out[1])),
        0.5 * ((p_in[2] + s * u_in[2]) + (p_out[2] + t * u_out[2])),
    ])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialScatteringPoint {
    pub material: String,
    pub atomic_z: f64,
    pub density_g_cm3: f64,
    pub radiation_length_mm: f64,
    pub highland_theta0_mrad: f64,
    pub highland_space_rms_mrad: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TomographyReport {
    pub target_material: TomographyMaterial,
    pub target_atomic_z: f64,
    pub target_density_g_cm3: f64,
    pub target_radiation_length_mm: f64,
    pub target_thick_mm: f64,
    pub target_z_center_mm: f64,
    pub x_over_x0: f64,
    pub muon_momentum_mev_c: f64,
    pub plane_z_positions_mm: [f64; 4],
    pub analytic_highland_theta0_mrad: f64,
    pub measured_rms_theta_x_mrad: f64,
    pub measured_rms_theta_y_mrad: f64,
    pub measured_rms_theta_space_mrad: f64,
    pub tracks_reconstructed: usize,
    pub angle_2d_bins: usize,
    pub angle_2d_max_mrad: f64,
    /// Row-major `angle_2d_bins x angle_2d_bins` histogram of `(dtheta_x, dtheta_y)` \[mrad\].
    pub angle_2d_counts: Vec<u32>,
    /// Reference Highland `theta_RMS` vs atomic number `Z` across all 6 materials at the active thickness & momentum.
    pub rms_vs_z_curve: Vec<MaterialScatteringPoint>,
    /// Reconstructed PoCA Z-profile bin centers \[mm\] spanning `[z_L1, z_U2]`.
    pub poca_z_centers_mm: Vec<f64>,
    pub poca_z_counts: Vec<u32>,
    /// Scattering-power (`theta^2`) weighted PoCA Z-profile \[mrad^2\].
    pub poca_z_scattering_power: Vec<f64>,
    pub reconstructed_target_z_mm: Option<f64>,
    /// Sampled 3D muon tracks `[x_U1, z_U1, x_U2, z_U2, x_L1, z_L1, x_L2, z_L2, theta_mrad]` for canvas drawing.
    pub sample_tracks_xz: Vec<[f64; 9]>,
    /// Estimated momentum loss in the target slab \[%\] ([`estimated_muon_momentum_loss_fraction`]).
    #[serde(default)]
    pub estimated_momentum_loss_pct: f64,
    /// Physics warnings (e.g. momentum loss above [`MOMENTUM_LOSS_WARN_FRACTION`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// 3D Voxel PoCA scattering-density reconstruction volume and CNR metrics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voxel_poca: Option<VoxelPocaVolume>,
}

/// Momentum-loss fraction above which the tomography report warns: Highland is evaluated
/// with the entry momentum, so theta_0 is underestimated in thick absorbers (benchmark n).
pub const MOMENTUM_LOSS_WARN_FRACTION: f64 = 0.20;

/// Estimated fractional momentum loss `1 - p_out/p_in` of a muon crossing `thick_mm` of
/// `material`, with a constant minimum-ionizing stopping power (a lower bound at GeV energies,
/// where dE/dx is above the minimum). Returns 1 when the muon stops.
pub fn estimated_muon_momentum_loss_fraction(
    material: TomographyMaterial,
    thick_mm: f64,
    p_mev_c: f64,
) -> f64 {
    if p_mev_c <= 0.0 {
        return 1.0;
    }
    let m = MUON_MASS_MEV;
    let e_in = (p_mev_c * p_mev_c + m * m).sqrt();
    let de = material.muon_min_ionizing_dedx_mev_cm2_g()
        * material.density_g_cm3()
        * (thick_mm.max(0.0) / 10.0);
    let e_out = e_in - de;
    if e_out <= m {
        return 1.0;
    }
    1.0 - (e_out * e_out - m * m).sqrt() / p_mev_c
}

/// 3D Voxel PoCA scattering density volume `lambda(x,y,z)` \[mrad^2/cm\] for embedded high-Z imaging.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoxelPocaVolume {
    pub nx: usize,
    pub ny: usize,
    pub nz: usize,
    pub x_min_mm: f64,
    pub x_max_mm: f64,
    pub y_min_mm: f64,
    pub y_max_mm: f64,
    pub z_min_mm: f64,
    pub z_max_mm: f64,
    pub voxel_size_mm: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_material: Option<TomographyMaterial>,
    pub embedded_center_mm: [f64; 3],
    pub embedded_size_mm: [f64; 3],
    pub voxels_populated: usize,
    pub max_lambda_mrad2_cm: f64,
    pub mean_obj_lambda_mrad2_cm: f64,
    pub mean_bg_lambda_mrad2_cm: f64,
    pub contrast_ratio: f64,
    /// Contrast-to-Noise Ratio `(mu_obj - mu_bg) / sqrt(0.5 * (var_obj + var_bg))`.
    pub cnr: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_voxel_center_mm: Option<[f64; 3]>,
    /// Flattened `[iz * ny * nx + iy * nx + ix]` scattering density `lambda` \[mrad^2/cm\].
    pub lambda_mrad2_cm: Vec<f32>,
    /// Flattened `[iz * ny * nx + iy * nx + ix]` reconstructed PoCA vertex counts per voxel.
    pub counts: Vec<u32>,
}

/// Realistic benchtop hardware trigger & coincidence readout chain report:
/// `Fast Comparator -> Monostable Pulse Stretcher (tau_stretch) -> Hardware AND Gate -> STM32 MCU Timer Capture`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareReadoutReport {
    pub comparator_prop_delay_ns: f64,
    pub pulse_stretch_ns: f64,
    pub min_and_overlap_ns: f64,
    pub effective_resolving_window_ns: f64,
    pub mcu_capture_latency_us: f64,
    pub mean_and_overlap_ns: f64,
    pub and_gate_rate_hz: f64,
    pub mcu_captured_rate_hz: f64,
    pub mcu_dead_time_loss_pct: f64,
    pub and_gate_events: usize,
    pub mcu_captured_events: usize,
    pub mcu_dropped_events: usize,
}

/// Builds the theoretical Highland `theta_RMS` vs `Z` curve for all 6 materials.
pub fn build_rms_vs_z_curve(
    thickness_mm: f64,
    momentum_mev_c: f64,
) -> Vec<MaterialScatteringPoint> {
    let mut pts: Vec<MaterialScatteringPoint> = TomographyMaterial::ALL
        .iter()
        .map(|&m| {
            let t0 = highland_muon_theta0_mrad(m, thickness_mm, momentum_mev_c);
            MaterialScatteringPoint {
                material: m.label().to_string(),
                atomic_z: m.atomic_z(),
                density_g_cm3: m.density_g_cm3(),
                radiation_length_mm: m.radiation_length_mm(),
                highland_theta0_mrad: t0,
                highland_space_rms_mrad: std::f64::consts::SQRT_2 * t0,
            }
        })
        .collect();
    pts.sort_by(|a, b| a.atomic_z.total_cmp(&b.atomic_z));
    pts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highland_scattering_strictly_orders_pb_gt_fe_gt_al_and_scales_with_radiation_length() {
        let p_mev_c = 3_000.0; // 3 GeV/c cosmic muon
        let thick_mm = 50.0;

        let th_pb = highland_muon_theta0_mrad(TomographyMaterial::Pb, thick_mm, p_mev_c);
        let th_fe = highland_muon_theta0_mrad(TomographyMaterial::Fe, thick_mm, p_mev_c);
        let th_al = highland_muon_theta0_mrad(TomographyMaterial::Al, thick_mm, p_mev_c);
        let th_air = highland_muon_theta0_mrad(TomographyMaterial::Air, thick_mm, p_mev_c);

        assert!(
            th_pb > th_fe && th_fe > th_al && th_al > th_air,
            "Highland ordering violated: Pb={th_pb:.3}, Fe={th_fe:.3}, Al={th_al:.3}, Air={th_air:.4} mrad"
        );

        // Verify exact PDG Highland formula value at x = 1.0 * X_0 (where ln(x/X_0) == 0 => log term == 1.0!)
        let x0_pb = TomographyMaterial::Pb.radiation_length_mm();
        assert!((x0_pb - 5.612_334_8).abs() < 1e-4, "Pb X_0 = {x0_pb} mm");
        let th_1x0_rad = highland_theta0_rad(x0_pb, x0_pb, p_mev_c, MUON_MASS_MEV, 1.0);
        let e_tot = (p_mev_c * p_mev_c + MUON_MASS_MEV * MUON_MASS_MEV).sqrt();
        let beta_cp = (p_mev_c / e_tot) * p_mev_c;
        let expected_1x0 = 13.6 / beta_cp;
        assert!(
            (th_1x0_rad - expected_1x0).abs() < 1e-15,
            "at x = X_0, Highland theta_0 must equal exact 13.6 / (beta*c*p)"
        );

        // Verify radiation-length scaling: quadrupling x/X_0 scales theta_0 by 2 * (1 + 0.038*ln(4))
        let th_4x0_rad = highland_theta0_rad(4.0 * x0_pb, x0_pb, p_mev_c, MUON_MASS_MEV, 1.0);
        let expected_ratio = 2.0 * (1.0 + 0.038 * 4.0_f64.ln());
        assert!(((th_4x0_rad / th_1x0_rad) - expected_ratio).abs() < 1e-12);
    }

    #[test]
    fn poca_3d_recovers_exact_scattering_vertex() {
        let vertex = [12.5, -7.0, 35.0];
        let u_in = [0.0, 0.0, -1.0];
        let theta = 0.035_f64; // 35 mrad scatter in +X
        let u_out = [theta.sin(), 0.0, -theta.cos()];
        let p_in = [
            vertex[0] - (-90.0) * u_in[0],
            vertex[1],
            vertex[2] - (-90.0) * u_in[2],
        ]; // 90 mm upstream
        let p_out = [
            vertex[0] + 110.0 * u_out[0],
            vertex[1],
            vertex[2] + 110.0 * u_out[2],
        ]; // 110 mm downstream
        let poca = compute_poca_3d(p_in, u_in, p_out, u_out).expect("PoCA must converge");
        assert!((poca[0] - vertex[0]).abs() < 1e-9);
        assert!((poca[1] - vertex[1]).abs() < 1e-9);
        assert!((poca[2] - vertex[2]).abs() < 1e-9);
    }

    #[test]
    fn ray_aabb_segment_computes_exact_chord_and_miss() {
        let seg = ray_aabb_segment(
            [10.0, 0.0, 200.0],
            [0.0, 0.0, -1.0],
            [-20.0, -20.0, -30.0],
            [40.0, 20.0, 30.0],
        )
        .expect("vertical ray through box must hit");
        assert!((seg.0 - 170.0).abs() < 1e-9);
        assert!((seg.1 - 230.0).abs() < 1e-9);
        assert!(ray_aabb_segment(
            [80.0, 0.0, 200.0],
            [0.0, 0.0, -1.0],
            [-20.0, -20.0, -30.0],
            [40.0, 20.0, 30.0],
        )
        .is_none());
    }
}

#[cfg(test)]
#[path = "highland_g4_tests.rs"]
mod highland_g4_tests;

#[cfg(test)]
#[path = "poca_phantom_tests.rs"]
mod poca_phantom_tests;

#[cfg(test)]
#[path = "momentum_loss_tests.rs"]
mod momentum_loss_tests;
