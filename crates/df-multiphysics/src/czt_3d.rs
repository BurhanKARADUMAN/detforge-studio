//! Full 3D pixelated / planar CZT (and semiconductor) FEM + Monte Carlo spectrometer simulator.
//!
//! Replaces the legacy 1D pixel-axis-only, full-energy-only MCA shortcut with:
//! 1. Pixel-edge-aligned 3D FEM electrostatics & Shockley–Ramo weighting potential (`df-fem`).
//! 2. True 3D photon transport using NIST XCOM cross-sections (`mu_pe`, `mu_compton`, `mu_rayleigh`),
//!    Klein–Nishina Compton scattering (`df_engine_lod0::sample_compton_edep_kev`), Molière–Thomas–Fermi
//!    Rayleigh scattering (`df_engine_lod0::RayleighSampler`), multi-scatter chains, and crystal escape.
//! 3. 3D Shockley–Ramo + Hecht trapping along the 3D field lines, lateral thermal electron diffusion
//!    (`sigma = sqrt(2 (kT/q) mu_e t_drift)`), and neighbor-pixel charge sharing.
//! 4. Configurable irradiation direction (`cathode` default, `anode`, `side`).
//! 5. Bin-width-independent FWHM via fine interpolated half-maximum crossings, documented tail
//!    definitions, and split-batch statistical uncertainties.

use crate::{semi_material, semiconductor_attenuation_per_cm};
use df_core::{Rng, ELECTRON_MASS_KEV};
use df_engine_lod0::{compton_edge_kev, sample_compton_edep_kev, RayleighSampler};
use df_fem::electrostatics::{weighting_potential, Electrostatics};
use df_fem::mesh::{box_mesh_with_pixel, Mesh};
use df_fem::sparse::Pcg;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Side of the crystal through which primary photons enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IrradiationSide {
    /// Photons enter through the planar cathode (`z = Lz`) travelling in `-z` (standard for CZT).
    #[default]
    Cathode,
    /// Photons enter through the anode face (`z = 0`) travelling in `+z`.
    Anode,
    /// Photons enter through the `x = 0` side face travelling in `+x`, uniform in depth `z`.
    Side,
}

impl IrradiationSide {
    pub fn as_str(self) -> &'static str {
        match self {
            IrradiationSide::Cathode => "cathode",
            IrradiationSide::Anode => "anode",
            IrradiationSide::Side => "side",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "cathode" | "katot" => Ok(IrradiationSide::Cathode),
            "anode" | "anot" => Ok(IrradiationSide::Anode),
            "side" | "yan" => Ok(IrradiationSide::Side),
            other => Err(format!(
                "unsupported irradiation side '{other}' (expected cathode, anode, or side)"
            )),
        }
    }
}

/// Request parameters for a 3D FEM + Monte Carlo CZT spectrum run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Czt3dRequest {
    pub material: String,
    pub energy_kev: f64,
    pub width_mm: f64,
    pub thickness_mm: f64,
    pub pixel_mm: f64,
    /// Centre-to-centre pixel pitch [mm] (defaults to `pixel_mm` when `None`).
    #[serde(default)]
    pub pixel_pitch_mm: Option<f64>,
    pub pixelated: bool,
    /// Cathode bias [V] (negative biases cathode so electrons drift to grounded anode at z=0).
    pub bias_v: f64,
    #[serde(default)]
    pub irradiation: IrradiationSide,
    /// Number of triggered readout events to accumulate.
    pub events: usize,
    /// Number of aligned FEM cells along each axis (`[cells, cells, cells]`).
    pub cells: usize,
    #[serde(default)]
    pub tau_e_us: Option<f64>,
    #[serde(default)]
    pub tau_h_us: Option<f64>,
    #[serde(default)]
    pub mu_e_cm2_vs: Option<f64>,
    #[serde(default)]
    pub mu_h_cm2_vs: Option<f64>,
    /// Equivalent noise charge [electrons rms].
    pub enc_electrons: f64,
    /// Operating temperature [K] for Einstein thermal diffusion `D = (kT/q) * mu`.
    pub temperature_k: f64,
    /// Display MCA histogram bins (FWHM is always evaluated on a finer internal grid).
    pub bins: usize,
    /// Pixel trigger threshold [keV] for single-pixel / charge-sharing classification.
    pub trigger_threshold_kev: f64,
    /// Reject multi-pixel / charge-shared events from the single-pixel spectrum when true.
    pub single_pixel_only: bool,
    /// Apply cathode-to-anode ratio depth-of-interaction (DOI) correction when true.
    pub doi_correction: bool,
    /// Minimum cathode-to-anode ratio retained during DOI correction (near-anode rejection cut).
    pub doi_cathode_cut: f64,
    /// Per-pixel DC leakage current [nA] for parallel shot noise (`ENC = sqrt(F_i * I * tau_s / q)`).
    #[serde(default)]
    pub leakage_current_na: f64,
    /// Optional explicit planar cathode electronic noise [electrons rms]. When `None`, derived from
    /// pixel noise plus planar cathode leakage shot noise (`N_pixels * leakage_current_na`).
    #[serde(default)]
    pub cathode_enc_electrons: Option<f64>,
    /// Optional unipolar CR-RC^4 spectroscopy shaping/peaking time [us] for exact Ramo-pulse
    /// ballistic deficit convolution on pixel and cathode channels (`None` = infinite shaping time).
    #[serde(default)]
    pub shaping_time_us: Option<f64>,
    /// Model incomplete charge collection in the unsteered inter-pixel dielectric gap
    /// (`gap = pixel_pitch_mm - pixel_mm`, Bolotnikov et al. IEEE TNS 46(3):187, 1999).
    #[serde(default)]
    pub inter_pixel_gap_loss: bool,
    pub seed: u64,
}

impl Default for Czt3dRequest {
    fn default() -> Self {
        Self {
            material: "czt".to_string(),
            energy_kev: 661.657,
            width_mm: 10.0,
            thickness_mm: 5.0,
            pixel_mm: 2.0,
            pixel_pitch_mm: None,
            pixelated: true,
            bias_v: -500.0,
            irradiation: IrradiationSide::Cathode,
            events: 6000,
            cells: 12,
            tau_e_us: None,
            tau_h_us: None,
            mu_e_cm2_vs: None,
            mu_h_cm2_vs: None,
            enc_electrons: 120.0,
            temperature_k: 298.15,
            bins: 120,
            trigger_threshold_kev: 15.0,
            single_pixel_only: false,
            doi_correction: false,
            doi_cathode_cut: 0.15,
            leakage_current_na: 0.0,
            cathode_enc_electrons: None,
            shaping_time_us: None,
            inter_pixel_gap_loss: false,
            seed: 2026_1222,
        }
    }
}

/// Output of a 3D FEM + Monte Carlo semiconductor spectrum simulation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Czt3dReport {
    pub material_name: String,
    pub pixelated: bool,
    pub irradiation_side: String,
    pub width_mm: f64,
    pub thickness_mm: f64,
    pub pixel_mm: f64,
    pub pixel_pitch_mm: f64,
    pub bias_v: f64,
    pub cells: usize,
    pub energy_kev: f64,
    pub phi_w_mid: f64,
    pub max_field_kv_cm: f64,
    pub mean_ez_v_cm: f64,
    pub lambda_e_over_l: f64,
    pub lambda_h_over_l: f64,
    pub total_primaries: usize,
    pub triggered_events: usize,
    pub single_pixel_events: usize,
    pub charge_shared_events: usize,
    pub charge_shared_fraction_pct: f64,
    pub compton_fraction_pct: f64,
    pub mean_cce_pct: f64,
    pub mean_cce_err_pct: f64,
    pub peak_energy_kev: f64,
    pub peak_energy_err_kev: f64,
    pub fwhm_kev: f64,
    pub fwhm_err_kev: f64,
    pub resolution_pct: f64,
    pub resolution_err_pct: f64,
    pub tail_fraction_pct: f64,
    pub tail_fraction_err_pct: f64,
    pub full_energy_tail_fraction_pct: f64,
    pub doi_corrected_fwhm_kev: Option<f64>,
    pub doi_corrected_resolution_pct: Option<f64>,
    pub doi_retained_fraction_pct: Option<f64>,
    pub fwhm_definition: String,
    pub tail_definition: String,
    pub cce_z_um: Vec<f64>,
    pub cce_total: Vec<f64>,
    pub cce_electron: Vec<f64>,
    pub cce_hole: Vec<f64>,
    pub ramo_phi_w: Vec<f64>,
    pub mca_energy_kev: Vec<f64>,
    pub mca_counts: Vec<u64>,
    pub mca_doi_counts: Option<Vec<u64>>,
    pub summary: String,
}

/// Fast O(log N) rectilinear lookup on the exact nodal solution of `box_mesh_with_pixel`.
struct RectilinearFemField {
    xs: Vec<f64>,
    ys: Vec<f64>,
    zs: Vec<f64>,
    potential: Vec<f64>,
    phi_w: Vec<f64>,
}

impl RectilinearFemField {
    fn from_box_mesh(mesh: &Mesh, potential: Vec<f64>, phi_w: Vec<f64>) -> Result<Self, String> {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut zs = Vec::new();
        for p in &mesh.nodes {
            if !xs.iter().any(|&v: &f64| (v - p[0]).abs() < 1e-12) {
                xs.push(p[0]);
            }
            if !ys.iter().any(|&v: &f64| (v - p[1]).abs() < 1e-12) {
                ys.push(p[1]);
            }
            if !zs.iter().any(|&v: &f64| (v - p[2]).abs() < 1e-12) {
                zs.push(p[2]);
            }
        }
        xs.sort_by(f64::total_cmp);
        ys.sort_by(f64::total_cmp);
        zs.sort_by(f64::total_cmp);
        if xs.len() * ys.len() * zs.len() != mesh.nodes.len() {
            return Err("mesh is not a structured tensor-product grid".to_string());
        }
        Ok(Self {
            xs,
            ys,
            zs,
            potential,
            phi_w,
        })
    }

    #[inline]
    fn idx(&self, i: usize, j: usize, k: usize) -> usize {
        i + self.xs.len() * (j + self.ys.len() * k)
    }

    #[inline]
    fn bracket(grid: &[f64], v: f64) -> (usize, f64, f64) {
        let last = grid.len() - 1;
        if v <= grid[0] {
            return (0, 0.0, (grid[1] - grid[0]).max(1e-15));
        }
        if v >= grid[last] {
            return (last - 1, 1.0, (grid[last] - grid[last - 1]).max(1e-15));
        }
        let hi = grid.partition_point(|&g| g < v).clamp(1, last);
        let lo = hi - 1;
        let h = (grid[hi] - grid[lo]).max(1e-15);
        (lo, ((v - grid[lo]) / h).clamp(0.0, 1.0), h)
    }

    #[inline]
    fn eval_scalar(&self, nodal: &[f64], r: [f64; 3]) -> f64 {
        let (ix, tx, _) = Self::bracket(&self.xs, r[0]);
        let (iy, ty, _) = Self::bracket(&self.ys, r[1]);
        let (iz, tz, _) = Self::bracket(&self.zs, r[2]);
        let c000 = nodal[self.idx(ix, iy, iz)];
        let c100 = nodal[self.idx(ix + 1, iy, iz)];
        let c010 = nodal[self.idx(ix, iy + 1, iz)];
        let c110 = nodal[self.idx(ix + 1, iy + 1, iz)];
        let c001 = nodal[self.idx(ix, iy, iz + 1)];
        let c101 = nodal[self.idx(ix + 1, iy, iz + 1)];
        let c011 = nodal[self.idx(ix, iy + 1, iz + 1)];
        let c111 = nodal[self.idx(ix + 1, iy + 1, iz + 1)];
        let c00 = c000 + tx * (c100 - c000);
        let c10 = c010 + tx * (c110 - c010);
        let c01 = c001 + tx * (c101 - c001);
        let c11 = c011 + tx * (c111 - c011);
        let c0 = c00 + ty * (c10 - c00);
        let c1 = c01 + ty * (c11 - c01);
        c0 + tz * (c1 - c0)
    }

    /// Returns `(phi_w, E = -grad V [V/m])` at `r` [m].
    #[inline]
    fn eval_phi_w_and_e(&self, r: [f64; 3]) -> (f64, [f64; 3]) {
        let (ix, tx, hx) = Self::bracket(&self.xs, r[0]);
        let (iy, ty, hy) = Self::bracket(&self.ys, r[1]);
        let (iz, tz, hz) = Self::bracket(&self.zs, r[2]);

        let i000 = self.idx(ix, iy, iz);
        let i100 = self.idx(ix + 1, iy, iz);
        let i010 = self.idx(ix, iy + 1, iz);
        let i110 = self.idx(ix + 1, iy + 1, iz);
        let i001 = self.idx(ix, iy, iz + 1);
        let i101 = self.idx(ix + 1, iy, iz + 1);
        let i011 = self.idx(ix, iy + 1, iz + 1);
        let i111 = self.idx(ix + 1, iy + 1, iz + 1);

        let phi_w = {
            let p = &self.phi_w;
            let c00 = p[i000] + tx * (p[i100] - p[i000]);
            let c10 = p[i010] + tx * (p[i110] - p[i010]);
            let c01 = p[i001] + tx * (p[i101] - p[i001]);
            let c11 = p[i011] + tx * (p[i111] - p[i011]);
            let c0 = c00 + ty * (c10 - c00);
            let c1 = c01 + ty * (c11 - c01);
            c0 + tz * (c1 - c0)
        };

        let v = &self.potential;
        let dv_dx = ((1.0 - ty) * (1.0 - tz) * (v[i100] - v[i000])
            + ty * (1.0 - tz) * (v[i110] - v[i010])
            + (1.0 - ty) * tz * (v[i101] - v[i001])
            + ty * tz * (v[i111] - v[i011]))
            / hx;
        let dv_dy = ((1.0 - tx) * (1.0 - tz) * (v[i010] - v[i000])
            + tx * (1.0 - tz) * (v[i110] - v[i100])
            + (1.0 - tx) * tz * (v[i011] - v[i001])
            + tx * tz * (v[i111] - v[i101]))
            / hy;
        let dv_dz = ((1.0 - tx) * (1.0 - ty) * (v[i001] - v[i000])
            + tx * (1.0 - ty) * (v[i101] - v[i100])
            + (1.0 - tx) * ty * (v[i011] - v[i010])
            + tx * ty * (v[i111] - v[i110]))
            / hz;

        (phi_w, [-dv_dx, -dv_dy, -dv_dz])
    }
}

/// Abramowitz & Stegun 7.1.26 error function approximation (max error < 1.5e-7).
#[inline]
fn erf_approx(x: f64) -> f64 {
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * ax);
    let y = 1.0
        - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t
            + 0.254_829_592)
            * t
            * (-ax * ax).exp();
    sign * y
}

/// Fraction of an isotropic 2D Gaussian charge cloud centered at `(x, y)` with std-dev `sigma`
/// falling inside the rectangular pixel `[x0, x1] × [y0, y1]`.
#[inline]
fn gaussian_pixel_fraction(x: f64, y: f64, sigma: f64, x0: f64, x1: f64, y0: f64, y1: f64) -> f64 {
    let inv = 1.0 / (std::f64::consts::SQRT_2 * sigma.max(1e-9));
    let fx = 0.5 * (erf_approx((x1 - x) * inv) - erf_approx((x0 - x) * inv));
    let fy = 0.5 * (erf_approx((y1 - y) * inv) - erf_approx((y0 - y) * inv));
    (fx * fy).clamp(0.0, 1.0)
}

#[inline]
fn rotate_dir(d: [f64; 3], cos_t: f64, phi: f64) -> [f64; 3] {
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let (sp, cp) = phi.sin_cos();
    if d[2].abs() > 0.999_999 {
        return [sin_t * cp, sin_t * sp, cos_t * d[2].signum()];
    }
    let den = (1.0 - d[2] * d[2]).sqrt();
    [
        sin_t * (d[0] * d[2] * cp - d[1] * sp) / den + d[0] * cos_t,
        sin_t * (d[1] * d[2] * cp + d[0] * sp) / den + d[1] * cos_t,
        -sin_t * cp * den + d[2] * cos_t,
    ]
}

#[inline]
fn box_exit_mm(pos: [f64; 3], dir: [f64; 3], l: [f64; 3]) -> f64 {
    let mut t_min = f64::INFINITY;
    for k in 0..3 {
        if dir[k] > 1e-12 {
            t_min = t_min.min((l[k] - pos[k]) / dir[k]);
        } else if dir[k] < -1e-12 {
            t_min = t_min.min(-pos[k] / dir[k]);
        }
    }
    t_min.max(0.0)
}

/// Evaluates the peak amplitude of a discrete induced current pulse `(t_k, dq_k)` convolved with
/// a normalized unipolar CR-RC^4 semi-Gaussian shaper of peaking time `tau_s` [s]:
/// `h(t) = (t / tau_s)^4 * exp(4 * (1 - t / tau_s))` (`max h = 1` at `t = tau_s`).
/// Returns exact ballistic-deficit-attenuated peak amplitude (equals `sum(dq_k)` when `t_k << tau_s`).
fn cr_rc4_shaped_peak(impulses: &[(f64, f64)], tau_s: f64) -> f64 {
    if impulses.is_empty() {
        return 0.0;
    }
    let total_q: f64 = impulses.iter().map(|&(_, q)| q).sum();
    if tau_s <= 0.0 || !tau_s.is_finite() {
        return total_q;
    }
    let mut t_max = 0.0_f64;
    for &(tk, _) in impulses {
        if tk > t_max {
            t_max = tk;
        }
    }
    if t_max <= 1e-3 * tau_s {
        return total_q;
    }
    let eval_at = |t: f64| -> f64 {
        let mut acc = 0.0;
        for &(tk, dq) in impulses {
            let dt = t - tk;
            if dt > 0.0 {
                let u = dt / tau_s;
                let h = u.powi(4) * (4.0 * (1.0 - u)).exp();
                acc += dq * h;
            }
        }
        acc
    };
    // Coarse scan over [0.6 * tau_s, t_max + 1.25 * tau_s] followed by local golden-section refinement
    let t_lo = 0.5 * tau_s;
    let t_hi = t_max + 1.25 * tau_s;
    let n_grid = 24usize;
    let dt_grid = (t_hi - t_lo) / (n_grid as f64);
    let mut best_t = tau_s;
    let mut best_v = eval_at(tau_s);
    for i in 0..=n_grid {
        let t = t_lo + (i as f64) * dt_grid;
        let v = eval_at(t);
        if v > best_v {
            best_v = v;
            best_t = t;
        }
    }
    // 6-step golden-section refinement around best_t
    let mut a = (best_t - dt_grid).max(1e-12);
    let mut b = best_t + dt_grid;
    let phi = 0.618_033_988_749_894_9_f64;
    for _ in 0..6 {
        let c = b - phi * (b - a);
        let d = a + phi * (b - a);
        let vc = eval_at(c);
        let vd = eval_at(d);
        if vc > best_v {
            best_v = vc;
        }
        if vd > best_v {
            best_v = vd;
        }
        if vc > vd {
            b = d;
        } else {
            a = c;
        }
    }
    best_v
}

/// Induced charge fractions `(cce_pixel, cce_neighbor, cce_cathode, q_e, q_h)` for one point
/// deposit at `r0_m` inside `[0, Lx] × [0, Ly] × [0, Lz]`.
#[allow(clippy::too_many_arguments)]
fn drift_deposit_3d(
    field: &RectilinearFemField,
    r0_m: [f64; 3],
    l_m: [f64; 3],
    pixel_bounds_m: Option<[f64; 4]>,
    gap_m: f64,
    shaping_time_s: Option<f64>,
    mu_e_cm2_vs: f64,
    mu_h_cm2_vs: f64,
    vsat_e_cm_s: f64,
    vsat_h_cm_s: f64,
    tau_e_s: f64,
    tau_h_s: f64,
    vt_volts: f64,
) -> (f64, f64, f64, f64, f64) {
    let steps = 32usize;
    let lz = l_m[2].max(1e-9);
    let mu_e_m = mu_e_cm2_vs * 1e-4;
    let mu_h_m = mu_h_cm2_vs * 1e-4;
    let vsat_e_m = vsat_e_cm_s * 1e-2;
    let vsat_h_m = vsat_h_cm_s * 1e-2;
    let track_shaping = shaping_time_s.is_some();
    let mut pix_impulses: [(f64, f64); 64] = [(0.0, 0.0); 64];
    let mut cath_impulses: [(f64, f64); 64] = [(0.0, 0.0); 64];
    let mut n_imp = 0usize;

    // 1. Electron drift from z0 -> 0 (toward anode along -E)
    let mut r = r0_m;
    let mut t_e = 0.0;
    let mut q_e = 0.0;
    let mut q_cath_e = 0.0;
    let z0 = r0_m[2].clamp(0.0, lz);
    let (mut phi_prev, _) = field.eval_phi_w_and_e(r);
    if z0 > 1e-9 {
        let dz_step = z0 / (steps as f64);
        for s in 0..steps {
            let (_, e_vec) = field.eval_phi_w_and_e(r);
            let ez_eff = e_vec[2].abs().max(1e3); // V/m
            let e_mag = (e_vec[0] * e_vec[0] + e_vec[1] * e_vec[1] + ez_eff * ez_eff).sqrt();
            let v_mag = (mu_e_m * e_mag) / (1.0 + (mu_e_m * e_mag) / vsat_e_m);
            let vz = (v_mag * (ez_eff / e_mag)).max(1e-3);
            let dt = dz_step / vz;
            // Lateral drift along -E_xy (sign matches electron drift toward z=0)
            let sign_e = if e_vec[2] >= 0.0 { -1.0 } else { 1.0 };
            let vx = sign_e * v_mag * (e_vec[0] / e_mag);
            let vy = sign_e * v_mag * (e_vec[1] / e_mag);
            let r_next = [
                (r[0] + vx * dt).clamp(0.0, l_m[0]),
                (r[1] + vy * dt).clamp(0.0, l_m[1]),
                (r[2] - dz_step).max(0.0),
            ];
            let phi_next = if s + 1 == steps {
                if let Some([x0, x1, y0, y1]) = pixel_bounds_m {
                    // Diffused electron cloud arrival footprint on the physical pixel pad
                    let t_tot = t_e + dt;
                    let sigma_diff = (2.0 * vt_volts * mu_e_m * t_tot).sqrt().max(1e-6);
                    gaussian_pixel_fraction(r_next[0], r_next[1], sigma_diff, x0, x1, y0, y1)
                } else {
                    1.0
                }
            } else {
                field.eval_scalar(&field.phi_w, r_next)
            };
            let t_mid = t_e + 0.5 * dt;
            let surv = (-t_mid / tau_e_s).exp();
            let dq_p = surv * (phi_next - phi_prev);
            let dq_c = surv * (dz_step / lz);
            q_e += dq_p;
            // Planar cathode weighting potential is Phi_c = z / Lz (electrons move -dz -> +dz/Lz)
            q_cath_e += dq_c;
            if track_shaping && n_imp < 64 {
                pix_impulses[n_imp] = (t_mid, dq_p);
                cath_impulses[n_imp] = (t_mid, dq_c);
                n_imp += 1;
            }
            t_e += dt;
            r = r_next;
            phi_prev = phi_next;
        }
    } else if let Some([x0, x1, y0, y1]) = pixel_bounds_m {
        // Interaction right at z=0: collected if inside pixel
        let inside = r[0] >= x0 && r[0] <= x1 && r[1] >= y0 && r[1] <= y1;
        q_e = if inside { 1.0 - phi_prev } else { -phi_prev };
        if track_shaping && n_imp < 64 {
            pix_impulses[n_imp] = (0.0, q_e);
            cath_impulses[n_imp] = (0.0, 0.0);
            n_imp += 1;
        }
    }

    let x_arr = r[0];
    let y_arr = r[1];
    let (f_pix_arr, f_nbr_arr) = if let Some([x0, x1, y0, y1]) = pixel_bounds_m {
        let sigma_diff = (2.0 * vt_volts * mu_e_m * t_e).sqrt().max(1e-6);
        let fp = gaussian_pixel_fraction(x_arr, y_arr, sigma_diff, x0, x1, y0, y1);
        let fnbr = if gap_m > 0.0 {
            // Unsteered inter-pixel dielectric gap [pad .. pad + gap]: charge landing inside
            // the gap is trapped on the inter-pixel surface and triggers neither pixel pad.
            let f_pad_plus_gap = gaussian_pixel_fraction(
                x_arr,
                y_arr,
                sigma_diff,
                x0 - gap_m,
                x1 + gap_m,
                y0 - gap_m,
                y1 + gap_m,
            );
            (1.0 - f_pad_plus_gap).clamp(0.0, 1.0)
        } else {
            (1.0 - fp).clamp(0.0, 1.0)
        };
        (fp, fnbr)
    } else {
        (1.0, 0.0)
    };

    // 2. Hole drift from z0 -> Lz (toward cathode along +E)
    let mut rh = r0_m;
    let mut t_h = 0.0;
    let mut q_h = 0.0;
    let mut q_cath_h = 0.0;
    let rem_z = (lz - z0).max(0.0);
    let (mut phi_h_prev, _) = field.eval_phi_w_and_e(rh);
    if rem_z > 1e-9 {
        let dz_step = rem_z / (steps as f64);
        for s in 0..steps {
            let (_, e_vec) = field.eval_phi_w_and_e(rh);
            let ez_eff = e_vec[2].abs().max(1e3);
            let e_mag = (e_vec[0] * e_vec[0] + e_vec[1] * e_vec[1] + ez_eff * ez_eff).sqrt();
            let v_mag = (mu_h_m * e_mag) / (1.0 + (mu_h_m * e_mag) / vsat_h_m);
            let vz = (v_mag * (ez_eff / e_mag)).max(1e-3);
            let dt = dz_step / vz;
            let sign_h = if e_vec[2] >= 0.0 { 1.0 } else { -1.0 };
            let vx = sign_h * v_mag * (e_vec[0] / e_mag);
            let vy = sign_h * v_mag * (e_vec[1] / e_mag);
            let r_next = [
                (rh[0] + vx * dt).clamp(0.0, l_m[0]),
                (rh[1] + vy * dt).clamp(0.0, l_m[1]),
                (rh[2] + dz_step).min(lz),
            ];
            let phi_next = if s + 1 == steps {
                0.0
            } else {
                field.eval_scalar(&field.phi_w, r_next)
            };
            let t_mid = t_h + 0.5 * dt;
            let surv = (-t_mid / tau_h_s).exp();
            // Positive charge moving down Phi_w induces positive current: -surv * dPhi_w
            let dq_p = -surv * (phi_next - phi_h_prev);
            let dq_c = surv * (dz_step / lz);
            q_h += dq_p;
            q_cath_h += dq_c;
            if track_shaping && n_imp < 64 {
                pix_impulses[n_imp] = (t_mid, dq_p);
                cath_impulses[n_imp] = (t_mid, dq_c);
                n_imp += 1;
            }
            t_h += dt;
            rh = r_next;
            phi_h_prev = phi_next;
        }
    }

    let (cce_pixel, cce_cathode) = if let Some(tau_s) = shaping_time_s {
        (
            cr_rc4_shaped_peak(&pix_impulses[..n_imp], tau_s).clamp(0.0, 1.05),
            cr_rc4_shaped_peak(&cath_impulses[..n_imp], tau_s).clamp(0.0, 1.05),
        )
    } else {
        (
            (q_e + q_h).clamp(0.0, 1.05),
            (q_cath_e + q_cath_h).clamp(0.0, 1.05),
        )
    };

    // Charge collected on neighboring anode pixels (excluding the central pixel and any
    // unsteered inter-pixel dielectric gap when `gap_m > 0`):
    let cce_neighbor = if pixel_bounds_m.is_some() {
        let surv_e_end = (-t_e / tau_e_s).exp();
        let _ = f_pix_arr;
        (f_nbr_arr * surv_e_end).clamp(0.0, 1.05)
    } else {
        0.0
    };

    (
        cce_pixel,
        cce_neighbor,
        cce_cathode,
        q_e.max(0.0),
        q_h.max(0.0),
    )
}

/// High-resolution bin-width-independent photopeak centroid, FWHM, and tail fraction.
#[derive(Debug, Clone, Copy)]
struct PeakMetrics {
    peak_kev: f64,
    fwhm_kev: f64,
    resolution_pct: f64,
    tail_fraction_pct: f64,
}

fn compute_peak_metrics(
    energies: &[f64],
    source_energy_kev: f64,
    sigma_tot_kev: f64,
) -> PeakMetrics {
    if energies.is_empty() {
        return PeakMetrics {
            peak_kev: source_energy_kev,
            fwhm_kev: 2.354_82 * sigma_tot_kev,
            resolution_pct: 100.0 * 2.354_82 * sigma_tot_kev / source_energy_kev.max(1e-6),
            tail_fraction_pct: 0.0,
        };
    }

    // Fine internal grid (0.25–0.50 keV) independent of display MCA binning
    let fine_w = (sigma_tot_kev * 0.25).clamp(0.25, 0.50);
    let e_hi_grid = source_energy_kev * 1.15;
    let n_fine = ((e_hi_grid / fine_w).ceil() as usize).clamp(64, 16_000);
    let mut counts = vec![0.0_f64; n_fine];
    for &e in energies {
        if e >= 0.0 && e < e_hi_grid {
            let b = ((e / fine_w).floor() as usize).min(n_fine - 1);
            counts[b] += 1.0;
        }
    }

    // Adaptive Gaussian kernel smoothing: narrow enough not to broaden a sharp photopeak,
    // wide enough (~1.5-2.0 keV minimum) to avoid latching onto 1-count noise spikes on broad
    // hole-trapped planar plateaus.
    let smooth_sigma_kev = (0.45 * sigma_tot_kev).max(1.25);
    let smooth_sigma_bins = (smooth_sigma_kev / fine_w).clamp(1.5, 16.0);
    let rad = (3.0 * smooth_sigma_bins).ceil() as usize;
    let mut kernel = Vec::with_capacity(2 * rad + 1);
    let mut ksum = 0.0;
    for d in -(rad as isize)..=(rad as isize) {
        let w = (-0.5 * ((d as f64) / smooth_sigma_bins).powi(2)).exp();
        kernel.push(w);
        ksum += w;
    }
    for w in &mut kernel {
        *w /= ksum;
    }
    let mut smooth = vec![0.0_f64; n_fine];
    for (i, s) in smooth.iter_mut().enumerate() {
        let mut acc = 0.0;
        for (ki, &kw) in kernel.iter().enumerate() {
            let j =
                (i as isize + ki as isize - rad as isize).clamp(0, (n_fine - 1) as isize) as usize;
            acc += counts[j] * kw;
        }
        *s = acc;
    }

    // Search for photopeak above the Compton edge (+ 3 sigma_tot) so the Compton continuum
    // never shadows the photopeak. Fall back to [0.50*E0, 1.10*E0] if photopeak shifted heavily.
    let e_comp = compton_edge_kev(source_energy_kev);
    let search_lo_kev = if source_energy_kev > 100.0 {
        (e_comp + 3.0 * sigma_tot_kev).min(source_energy_kev * 0.85)
    } else {
        source_energy_kev * 0.50
    };
    let mut b_lo = ((search_lo_kev / fine_w).floor() as usize).min(n_fine - 1);
    let b_hi = (((source_energy_kev * 1.10) / fine_w).ceil() as usize).min(n_fine - 1);

    let find_max_in = |lo: usize, hi: usize| -> (usize, f64) {
        let mut best_i = lo;
        let mut best_v = -1.0_f64;
        for (i, &v) in smooth.iter().enumerate().take(hi + 1).skip(lo) {
            if v > best_v {
                best_v = v;
                best_i = i;
            }
        }
        (best_i, best_v)
    };

    let (mut pk_i, mut pk_v) = find_max_in(b_lo, b_hi);
    if pk_v <= 0.0 {
        b_lo = (((source_energy_kev * 0.40) / fine_w).floor() as usize).min(n_fine - 1);
        (pk_i, pk_v) = find_max_in(b_lo, b_hi);
    }

    // Sub-bin quadratic peak position
    let peak_kev = if pk_i > 0 && pk_i + 1 < n_fine {
        let y0 = smooth[pk_i - 1];
        let y1 = smooth[pk_i];
        let y2 = smooth[pk_i + 1];
        let denom = y0 - 2.0 * y1 + y2;
        let delta = if denom.abs() > 1e-12 {
            (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        ((pk_i as f64) + 0.5 + delta) * fine_w
    } else {
        ((pk_i as f64) + 0.5) * fine_w
    };

    // Linearly interpolated half-maximum crossings (deconvolving smoothing kernel).
    // Walk outward from pk_i to the farthest crossing within the photopeak band so small
    // statistical dips on a broad trapped plateau do not understate the true width.
    let half = 0.5 * pk_v;
    let mut lo_e = ((b_lo as f64) + 0.5) * fine_w;
    for i in (b_lo + 1..=pk_i).rev() {
        if smooth[i - 1] <= half && smooth[i] >= half {
            let frac = (half - smooth[i - 1]) / (smooth[i] - smooth[i - 1]).max(1e-12);
            lo_e = ((i - 1) as f64 + 0.5 + frac) * fine_w;
            break;
        }
    }
    let mut hi_e = ((b_hi as f64) + 0.5) * fine_w;
    for i in pk_i..b_hi.min(n_fine - 1) {
        if smooth[i] >= half && smooth[i + 1] <= half {
            let frac = (smooth[i] - half) / (smooth[i] - smooth[i + 1]).max(1e-12);
            hi_e = ((i as f64) + 0.5 + frac) * fine_w;
            break;
        }
    }
    let fwhm_smooth = (hi_e - lo_e).max(2.354_82 * sigma_tot_kev);
    let smooth_fwhm = 2.354_82 * smooth_sigma_bins * fine_w;
    let fwhm_kev = if fwhm_smooth > smooth_fwhm {
        (fwhm_smooth * fwhm_smooth - smooth_fwhm * smooth_fwhm)
            .sqrt()
            .max(2.354_82 * sigma_tot_kev)
    } else {
        fwhm_smooth
    };
    let resolution_pct = (fwhm_kev / peak_kev.max(1e-6)) * 100.0;

    // Documented photopeak tail fraction:
    // Fraction of photopeak-region events (E > E_window_lo, excluding Compton continuum)
    // that fall below E_peak - 1.5 * FWHM.
    let e_window_lo = if source_energy_kev > 100.0 {
        (e_comp + 3.0 * sigma_tot_kev).min(peak_kev * 0.78)
    } else {
        peak_kev * 0.50
    };
    let mut n_region = 0usize;
    let mut n_tail = 0usize;
    let tail_cut = peak_kev - 1.5 * fwhm_kev;
    for &e in energies {
        if e > e_window_lo && e <= source_energy_kev * 1.12 {
            n_region += 1;
            if e < tail_cut {
                n_tail += 1;
            }
        }
    }
    let tail_fraction_pct = if n_region > 0 {
        100.0 * (n_tail as f64) / (n_region as f64)
    } else {
        0.0
    };

    PeakMetrics {
        peak_kev,
        fwhm_kev,
        resolution_pct,
        tail_fraction_pct,
    }
}

/// Depth-of-interaction correction matching Lucchetta et al. (arXiv:2204.00475) Eq. (1)–(2):
/// bins the cathode-to-anode ratio `r = S_cath / S_pixel` of photopeak events, fits the median
/// photopeak response `M(r)`, applies `S_corr = S_pixel * (M_ref / M(r))`, and rejects events
/// near the anode (`r < doi_cathode_cut`).
fn apply_doi_correction(
    pixel_e: &[f64],
    cath_e: &[f64],
    source_energy_kev: f64,
    sigma_tot_kev: f64,
    cathode_cut: f64,
) -> (Vec<f64>, f64) {
    let n = pixel_e.len();
    if n < 50 {
        return (pixel_e.to_vec(), 100.0);
    }
    let n_rbins = 12usize;
    let r_lo = cathode_cut.clamp(0.05, 0.50);
    let r_hi = 1.05;
    let r_w = (r_hi - r_lo) / (n_rbins as f64);
    let e_comp = compton_edge_kev(source_energy_kev);
    let pk_search_lo = (e_comp + 3.0 * sigma_tot_kev).min(source_energy_kev * 0.80);

    let mut bin_peaks = vec![Vec::<f64>::new(); n_rbins];
    for i in 0..n {
        let ep = pixel_e[i];
        let ec = cath_e[i];
        if ep <= pk_search_lo {
            continue;
        }
        let r = ec / ep.max(1e-6);
        if r >= r_lo && r < r_hi {
            let b = (((r - r_lo) / r_w).floor() as usize).min(n_rbins - 1);
            bin_peaks[b].push(ep);
        }
    }

    let mut centers = Vec::new();
    let mut medians = Vec::new();
    for (b, vals) in bin_peaks.iter_mut().enumerate() {
        if vals.len() >= 8 {
            vals.sort_by(f64::total_cmp);
            // Upper-half median tracks the photopeak ridge cleanly against left-hand trapping tail
            let med = vals[(vals.len() * 55) / 100];
            centers.push(r_lo + ((b as f64) + 0.5) * r_w);
            medians.push(med);
        }
    }
    if centers.len() < 2 {
        return (pixel_e.to_vec(), 100.0);
    }

    let m_ref = source_energy_kev;
    let interp_m = |r: f64| -> f64 {
        if r <= centers[0] {
            return medians[0];
        }
        let last = centers.len() - 1;
        if r >= centers[last] {
            return medians[last];
        }
        let i1 = centers.partition_point(|&v| v < r).min(last);
        let i0 = i1 - 1;
        let t = (r - centers[i0]) / (centers[i1] - centers[i0]).max(1e-12);
        medians[i0] + t * (medians[i1] - medians[i0])
    };

    let mut corrected = Vec::with_capacity(n);
    for i in 0..n {
        let ep = pixel_e[i];
        let ec = cath_e[i];
        let r = ec / ep.max(1e-6);
        if r < r_lo {
            continue;
        }
        let m_r = interp_m(r).max(0.2 * source_energy_kev);
        corrected.push(ep * (m_ref / m_r));
    }
    let retained_pct = 100.0 * (corrected.len() as f64) / (n as f64);
    (corrected, retained_pct)
}

fn mean_and_stderr(vals: &[f64]) -> (f64, f64) {
    if vals.is_empty() {
        return (0.0, 0.0);
    }
    let n = vals.len() as f64;
    let mean = vals.iter().sum::<f64>() / n;
    if vals.len() < 2 {
        return (mean, 0.0);
    }
    let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    (mean, (var / n).sqrt())
}

/// Runs the full 3D FEM + Monte Carlo CZT / semiconductor spectrometer simulation.
pub fn run_czt_3d_simulation(req: &Czt3dRequest) -> Result<Czt3dReport, String> {
    if !(req.energy_kev.is_finite() && (10.0..=3000.0).contains(&req.energy_kev)) {
        return Err("energy_kev must be in [10, 3000] keV".to_string());
    }
    if !(req.width_mm.is_finite() && (2.0..=50.0).contains(&req.width_mm)) {
        return Err("width_mm must be in [2, 50] mm".to_string());
    }
    if !(req.thickness_mm.is_finite() && (0.5..=25.0).contains(&req.thickness_mm)) {
        return Err("thickness_mm must be in [0.5, 25] mm".to_string());
    }
    if req.pixelated
        && !(req.pixel_mm.is_finite() && req.pixel_mm >= 0.25 && req.pixel_mm < req.width_mm)
    {
        return Err(format!(
            "pixel_mm must be in [0.25, {:.2}) mm",
            req.width_mm
        ));
    }
    if !(req.bias_v.is_finite() && (10.0..=10_000.0).contains(&req.bias_v.abs())) {
        return Err("|bias_v| must be in [10, 10000] V".to_string());
    }

    let mat = semi_material(&req.material);
    let cells = req.cells.clamp(8, 24);
    let events_target = req.events.clamp(500, 50_000);
    let lx_mm = req.width_mm;
    let ly_mm = req.width_mm;
    let lz_mm = req.thickness_mm;
    let l_m = [lx_mm * 1e-3, ly_mm * 1e-3, lz_mm * 1e-3];
    let pitch_mm = req.pixel_pitch_mm.unwrap_or(req.pixel_mm).max(req.pixel_mm);

    // 1. Solve pixel-edge-aligned 3D FEM electrostatics & weighting potential
    let pixel_arg = req
        .pixelated
        .then_some([req.pixel_mm * 1e-3, req.pixel_mm * 1e-3]);
    let mesh = box_mesh_with_pixel(l_m, [cells, cells, cells], pixel_arg);
    let eps_r = match mat.id {
        "si" => 11.7,
        "hpge" => 16.0,
        "gaas" => 12.9,
        "cdte" => 10.2,
        _ => 10.9, // CZT
    };
    let eps_map: BTreeMap<u32, f64> = [(1, eps_r)].into();
    let mut potentials: BTreeMap<u32, f64> = [(5, 0.0), (6, -req.bias_v.abs())].into();
    if req.pixelated {
        potentials.insert(7, 0.0);
    }
    let solver = Pcg::default();
    let drift = Electrostatics {
        eps_r: eps_map.clone(),
        potentials,
        ..Default::default()
    }
    .solve(&mesh, &solver)?;
    let w_field = if req.pixelated {
        weighting_potential(&mesh, &eps_map, 7, &[5, 6], &solver)?
    } else {
        weighting_potential(&mesh, &eps_map, 5, &[6], &solver)?
    };
    let max_field_kv_cm = drift
        .e_field
        .iter()
        .map(|e| (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt())
        .fold(0.0_f64, f64::max)
        / 1e5;

    let field = RectilinearFemField::from_box_mesh(&mesh, drift.potential, w_field.potential)?;
    let mid_m = [0.5 * l_m[0], 0.5 * l_m[1], 0.5 * l_m[2]];
    let (phi_w_mid, _) = field.eval_phi_w_and_e(mid_m);

    // 2. Transport parameters
    let mu_e = req.mu_e_cm2_vs.filter(|&v| v > 0.0).unwrap_or(mat.mu_e);
    let mu_h = req.mu_h_cm2_vs.filter(|&v| v > 0.0).unwrap_or(mat.mu_h);
    let tau_e_us = req.tau_e_us.filter(|&v| v > 0.0).unwrap_or(mat.tau_e_us);
    let tau_h_us = req.tau_h_us.filter(|&v| v > 0.0).unwrap_or(mat.tau_h_us);
    let tau_e_s = tau_e_us * 1e-6;
    let tau_h_s = tau_h_us * 1e-6;
    let vt_volts = 8.617_333_262e-5 * req.temperature_k.clamp(50.0, 500.0);

    let mean_ez_v_cm = (req.bias_v.abs() / (lz_mm * 0.1)).max(10.0);
    let ve_cm_s = (mu_e * mean_ez_v_cm) / (1.0 + (mu_e * mean_ez_v_cm) / mat.vsat_e);
    let vh_cm_s = (mu_h * mean_ez_v_cm) / (1.0 + (mu_h * mean_ez_v_cm) / mat.vsat_h);
    let lambda_e_over_l = (ve_cm_s * tau_e_s) / (lz_mm * 0.1);
    let lambda_h_over_l = (vh_cm_s * tau_h_s) / (lz_mm * 0.1);

    let pixel_bounds_m = req.pixelated.then_some([
        0.5 * (l_m[0] - req.pixel_mm * 1e-3),
        0.5 * (l_m[0] + req.pixel_mm * 1e-3),
        0.5 * (l_m[1] - req.pixel_mm * 1e-3),
        0.5 * (l_m[1] + req.pixel_mm * 1e-3),
    ]);
    let gap_m = if req.pixelated && req.inter_pixel_gap_loss {
        ((pitch_mm - req.pixel_mm).max(0.0)) * 1e-3
    } else {
        0.0
    };
    let shaping_time_s = req.shaping_time_us.filter(|&v| v > 0.0).map(|v| v * 1e-6);

    // 3. Central-axis CCE(z) & Phi_w(z) profile for diagnostic plots
    let n_prof = 41usize;
    let mut cce_z_um = Vec::with_capacity(n_prof);
    let mut cce_total = Vec::with_capacity(n_prof);
    let mut cce_electron = Vec::with_capacity(n_prof);
    let mut cce_hole = Vec::with_capacity(n_prof);
    let mut ramo_phi_w = Vec::with_capacity(n_prof);
    for i in 0..n_prof {
        let z_m = l_m[2] * (i as f64) / ((n_prof - 1) as f64);
        let r = [0.5 * l_m[0], 0.5 * l_m[1], z_m];
        let (ct, _, _, qe, qh) = drift_deposit_3d(
            &field,
            r,
            l_m,
            pixel_bounds_m,
            gap_m,
            shaping_time_s,
            mu_e,
            mu_h,
            mat.vsat_e,
            mat.vsat_h,
            tau_e_s,
            tau_h_s,
            vt_volts,
        );
        cce_z_um.push(z_m * 1e6);
        cce_total.push(ct);
        cce_electron.push(qe);
        cce_hole.push(qh);
        ramo_phi_w.push(field.eval_scalar(&field.phi_w, r));
    }

    // 4. 3D Photon Transport (NIST XCOM + Klein–Nishina + Rayleigh + Multi-Scatter + Escape)
    let mass_fracs: &[(u32, f64)] = match mat.id {
        "si" => &[(14, 1.0)],
        "hpge" => &[(32, 1.0)],
        "cdte" => &[(48, 0.46835), (52, 0.53165)],
        _ => &[(30, 0.033879), (48, 0.421528), (52, 0.544593)], // PDG 2024 CZT
    };
    let rayleigh = RayleighSampler::new(mass_fracs);

    // Pixel & cathode electronic noise including parallel leakage shot noise:
    // ENC_leak = sqrt(F_i * I_leak * tau_s / q_e), F_i = 0.924 (CR-RC^4, Spieler 2005 Eq. 3.39).
    const Q_E: f64 = 1.602_176_634e-19;
    const F_I_CRRC4: f64 = 0.924;
    let tau_noise_s = shaping_time_s.unwrap_or(1.0e-6);
    let i_leak_a = req.leakage_current_na.max(0.0) * 1e-9;
    let enc_leak_pix = if i_leak_a > 0.0 {
        (F_I_CRRC4 * i_leak_a * tau_noise_s / Q_E).sqrt()
    } else {
        0.0
    };
    let enc = req.enc_electrons.max(0.0).hypot(enc_leak_pix);
    let sigma_elec_kev = (enc * mat.w_ev) * 1e-3;
    let enc_cath = if let Some(ec) = req.cathode_enc_electrons {
        ec.max(0.0)
    } else if i_leak_a > 0.0 && req.pixelated {
        let n_pix = ((lx_mm / pitch_mm).round().max(1.0)) * ((ly_mm / pitch_mm).round().max(1.0));
        let enc_leak_cath = (F_I_CRRC4 * (n_pix * i_leak_a) * tau_noise_s / Q_E).sqrt();
        (req.enc_electrons.max(0.0) * 1.2).hypot(enc_leak_cath)
    } else {
        enc * 1.2
    };
    let sigma_cath_kev = (enc_cath * mat.w_ev) * 1e-3;
    let n_eh_full = (req.energy_kev * 1e3) / mat.w_ev;
    let sigma_fano_full_kev = (mat.fano * n_eh_full).sqrt() * mat.w_ev * 1e-3;
    let sigma_tot_full_kev = (sigma_fano_full_kev.powi(2) + sigma_elec_kev.powi(2)).sqrt();

    let trig_th_kev = req.trigger_threshold_kev.max(1.0);
    // Flood-illumination lateral window covering the central pixel + surrounding neighbors
    // (3x3 pixel pitch footprint) so lateral Compton scatter & diffusion into/out of central
    // pixel are sampled without wasting histories far outside the readout pixel.
    let (illum_x0, illum_x1, illum_y0, illum_y1) = if req.pixelated {
        let half_span = (1.5 * pitch_mm).min(0.5 * lx_mm);
        (
            (0.5 * lx_mm - half_span).max(0.0),
            (0.5 * lx_mm + half_span).min(lx_mm),
            (0.5 * ly_mm - half_span).max(0.0),
            (0.5 * ly_mm + half_span).min(ly_mm),
        )
    } else {
        (0.0, lx_mm, 0.0, ly_mm)
    };

    let l_mm = [lx_mm, ly_mm, lz_mm];
    let mut rng = Rng::new(req.seed);
    let max_primaries = events_target.saturating_mul(250).max(200_000);

    let mut total_primaries = 0usize;
    let mut triggered_events = 0usize;
    let mut single_pixel_events = 0usize;
    let mut charge_shared_events = 0usize;
    let mut compton_only_events = 0usize;

    let mut energies_kev = Vec::with_capacity(events_target);
    let mut cath_energies_kev = Vec::with_capacity(events_target);
    let mut full_energy_cce = Vec::with_capacity(events_target);
    let mut full_energy_measured = Vec::with_capacity(events_target);

    while energies_kev.len() < events_target && total_primaries < max_primaries {
        total_primaries += 1;

        let (mut pos, mut dir) = match req.irradiation {
            IrradiationSide::Cathode => {
                let x = illum_x0 + (illum_x1 - illum_x0) * rng.next_f64();
                let y = illum_y0 + (illum_y1 - illum_y0) * rng.next_f64();
                ([x, y, lz_mm - 1e-6], [0.0, 0.0, -1.0])
            }
            IrradiationSide::Anode => {
                let x = illum_x0 + (illum_x1 - illum_x0) * rng.next_f64();
                let y = illum_y0 + (illum_y1 - illum_y0) * rng.next_f64();
                ([x, y, 1e-6], [0.0, 0.0, 1.0])
            }
            IrradiationSide::Side => {
                let y = illum_y0 + (illum_y1 - illum_y0) * rng.next_f64();
                let z = lz_mm * rng.next_f64();
                ([1e-6, y, z], [1.0, 0.0, 0.0])
            }
        };

        let mut e_cur = req.energy_kev;
        let mut total_edep_kev = 0.0;
        let mut pix_signal_kev = 0.0;
        let mut nbr_signal_kev = 0.0;
        let mut cath_signal_kev = 0.0;

        for _step in 0..16usize {
            let d_exit = box_exit_mm(pos, dir, l_mm);
            if d_exit <= 1e-9 {
                break;
            }
            let att = semiconductor_attenuation_per_cm(mat.id, e_cur);
            let mu_mm = att.mu_total_per_cm * 0.1;
            if mu_mm <= 0.0 {
                break;
            }
            let s = -rng.next_f64().max(1e-15).ln() / mu_mm;
            if s >= d_exit {
                break; // escapes crystal
            }
            for k in 0..3 {
                pos[k] = (pos[k] + s * dir[k]).clamp(0.0, l_mm[k]);
            }

            let pick = rng.next_f64() * att.mu_total_per_cm;
            let (edep_step, stop_track) = if pick < att.mu_pe_per_cm {
                (e_cur, true)
            } else if pick < att.mu_pe_per_cm + att.mu_compton_per_cm {
                let d_e = sample_compton_edep_kev(&mut rng, e_cur);
                let e_new = e_cur - d_e;
                if e_new <= 1.0 {
                    (e_cur, true)
                } else {
                    let cos_t =
                        (1.0 + ELECTRON_MASS_KEV * (1.0 / e_cur - 1.0 / e_new)).clamp(-1.0, 1.0);
                    let phi = std::f64::consts::TAU * rng.next_f64();
                    dir = rotate_dir(dir, cos_t, phi);
                    e_cur = e_new;
                    (d_e, false)
                }
            } else {
                // Rayleigh coherent scatter: direction change, zero energy deposit
                if let Some(ref rs) = rayleigh {
                    let cos_t = rs.sample_cos(&mut rng, e_cur);
                    let phi = std::f64::consts::TAU * rng.next_f64();
                    dir = rotate_dir(dir, cos_t, phi);
                }
                (0.0, false)
            };

            if edep_step > 0.0 {
                total_edep_kev += edep_step;
                let r_m = [pos[0] * 1e-3, pos[1] * 1e-3, pos[2] * 1e-3];
                let (cce_p, cce_n, cce_c, _, _) = drift_deposit_3d(
                    &field,
                    r_m,
                    l_m,
                    pixel_bounds_m,
                    gap_m,
                    shaping_time_s,
                    mu_e,
                    mu_h,
                    mat.vsat_e,
                    mat.vsat_h,
                    tau_e_s,
                    tau_h_s,
                    vt_volts,
                );
                pix_signal_kev += edep_step * cce_p;
                nbr_signal_kev += edep_step * cce_n;
                cath_signal_kev += edep_step * cce_c;
            }
            if stop_track {
                break;
            }
        }

        if total_edep_kev <= 0.0 {
            continue;
        }

        // Electronic + Fano noise on central pixel signal
        let sigma_fano =
            ((mat.fano * (pix_signal_kev.max(0.0) * 1e3 / mat.w_ev)).sqrt() * mat.w_ev) * 1e-3;
        let sigma_ev = (sigma_fano.powi(2) + sigma_elec_kev.powi(2)).sqrt();
        let e_meas = (pix_signal_kev + rng.next_normal(0.0, sigma_ev)).max(0.0);
        if e_meas < trig_th_kev {
            continue;
        }

        triggered_events += 1;
        let is_shared = req.pixelated && nbr_signal_kev >= trig_th_kev;
        if is_shared {
            charge_shared_events += 1;
            if req.single_pixel_only {
                continue;
            }
        } else {
            single_pixel_events += 1;
        }

        let is_full_energy = total_edep_kev >= 0.99 * req.energy_kev;
        if !is_full_energy {
            compton_only_events += 1;
        } else if !is_shared {
            // Single-pixel full-energy events measure true pixel CCE without mixing geometric
            // multi-pixel energy splitting into charge-collection efficiency.
            full_energy_cce.push((pix_signal_kev / req.energy_kev).clamp(0.0, 1.05));
            full_energy_measured.push(e_meas);
        }

        let c_meas = (cath_signal_kev + rng.next_normal(0.0, sigma_cath_kev)).max(0.0);
        energies_kev.push(e_meas);
        cath_energies_kev.push(c_meas);
    }

    // 5. Compute continuous FWHM, documented tail, and 8-batch statistical uncertainties
    let overall = compute_peak_metrics(&energies_kev, req.energy_kev, sigma_tot_full_kev);
    let n_batches = 8usize;
    let mut b_peak = Vec::with_capacity(n_batches);
    let mut b_fwhm = Vec::with_capacity(n_batches);
    let mut b_res = Vec::with_capacity(n_batches);
    let mut b_tail = Vec::with_capacity(n_batches);
    let chunk = (energies_kev.len() / n_batches).max(1);
    if energies_kev.len() >= n_batches * 40 {
        for b in 0..n_batches {
            let s = b * chunk;
            let e = if b + 1 == n_batches {
                energies_kev.len()
            } else {
                (s + chunk).min(energies_kev.len())
            };
            let bm = compute_peak_metrics(&energies_kev[s..e], req.energy_kev, sigma_tot_full_kev);
            b_peak.push(bm.peak_kev);
            b_fwhm.push(bm.fwhm_kev);
            b_res.push(bm.resolution_pct);
            b_tail.push(bm.tail_fraction_pct);
        }
    }
    let (_, peak_energy_err_kev) = mean_and_stderr(&b_peak);
    let (_, fwhm_err_kev) = mean_and_stderr(&b_fwhm);
    let (_, resolution_err_pct) = mean_and_stderr(&b_res);
    let (_, tail_fraction_err_pct) = mean_and_stderr(&b_tail);

    let (mean_cce, cce_se) = mean_and_stderr(&full_energy_cce);
    let mean_cce_pct = mean_cce * 100.0;
    let mean_cce_err_pct = cce_se * 100.0;

    let full_energy_tail_fraction_pct = if !full_energy_measured.is_empty() {
        let cut = overall.peak_kev - 1.5 * overall.fwhm_kev;
        let nt = full_energy_measured.iter().filter(|&&e| e < cut).count();
        100.0 * (nt as f64) / (full_energy_measured.len() as f64)
    } else {
        0.0
    };

    // 6. Display MCA histogram (spanning 0..1.12 * E0 so Compton continuum + photopeak are visible)
    let bins = req.bins.clamp(32, 512);
    let e_min = 0.0;
    let e_max = req.energy_kev * 1.12;
    let bin_w = (e_max - e_min) / (bins as f64);
    let mut mca_counts = vec![0u64; bins];
    for &e in &energies_kev {
        if e >= e_min && e < e_max {
            let b = (((e - e_min) / bin_w).floor() as usize).min(bins - 1);
            mca_counts[b] += 1;
        }
    }
    let mca_energy_kev: Vec<f64> = (0..bins)
        .map(|i| e_min + ((i as f64) + 0.5) * bin_w)
        .collect();

    // 7. Optional DOI correction (cathode/anode ratio)
    let (
        doi_corrected_fwhm_kev,
        doi_corrected_resolution_pct,
        doi_retained_fraction_pct,
        mca_doi_counts,
    ) = if req.doi_correction {
        let (corr, ret_pct) = apply_doi_correction(
            &energies_kev,
            &cath_energies_kev,
            req.energy_kev,
            sigma_tot_full_kev,
            req.doi_cathode_cut,
        );
        let dm = compute_peak_metrics(&corr, req.energy_kev, sigma_tot_full_kev);
        let mut dc = vec![0u64; bins];
        for &e in &corr {
            if e >= e_min && e < e_max {
                let b = (((e - e_min) / bin_w).floor() as usize).min(bins - 1);
                dc[b] += 1;
            }
        }
        (
            Some(dm.fwhm_kev),
            Some(dm.resolution_pct),
            Some(ret_pct),
            Some(dc),
        )
    } else {
        (None, None, None, None)
    };

    let charge_shared_fraction_pct = if triggered_events > 0 {
        100.0 * (charge_shared_events as f64) / (triggered_events as f64)
    } else {
        0.0
    };
    let compton_fraction_pct = if !energies_kev.is_empty() {
        100.0 * (compton_only_events as f64) / (energies_kev.len() as f64)
    } else {
        0.0
    };

    let fwhm_definition =
        "Linearly interpolated half-maximum crossings on a 0.25-0.50 keV fine photopeak histogram (independent of display MCA binning)."
            .to_string();
    let tail_definition =
        "Percentage of photopeak-region counts (above Compton edge + 3*sigma_tot, excluding Compton continuum) with E < E_peak - 1.5*FWHM."
            .to_string();

    let geom_label = if req.pixelated {
        format!(
            "Pixelated {:.2}x{:.2} mm (pitch {:.2} mm)",
            req.pixel_mm, req.pixel_mm, pitch_mm
        )
    } else {
        "Planar".to_string()
    };
    let summary = format!(
        "{} 3D FEM+MC {} ({:.1}x{:.1}x{:.1} mm, {} irradiation, {:.0} V, {}^3 mesh, {:.1} keV): \
         Phi_w(mid)={:.4}, Mean CCE={:.2}+/-{:.2}%, Peak={:.2}+/-{:.2} keV, FWHM={:.2}+/-{:.2} keV (R={:.2}%), \
         Photopeak tail={:.1}+/-{:.1}%, Compton={:.1}%, Charge-shared={:.1}%.",
        mat.name,
        geom_label,
        lx_mm,
        ly_mm,
        lz_mm,
        req.irradiation.as_str(),
        req.bias_v,
        cells,
        req.energy_kev,
        phi_w_mid,
        mean_cce_pct,
        mean_cce_err_pct,
        overall.peak_kev,
        peak_energy_err_kev,
        overall.fwhm_kev,
        fwhm_err_kev,
        overall.resolution_pct,
        overall.tail_fraction_pct,
        tail_fraction_err_pct,
        compton_fraction_pct,
        charge_shared_fraction_pct,
    );

    Ok(Czt3dReport {
        material_name: mat.name.to_string(),
        pixelated: req.pixelated,
        irradiation_side: req.irradiation.as_str().to_string(),
        width_mm: lx_mm,
        thickness_mm: lz_mm,
        pixel_mm: req.pixel_mm,
        pixel_pitch_mm: pitch_mm,
        bias_v: req.bias_v,
        cells,
        energy_kev: req.energy_kev,
        phi_w_mid,
        max_field_kv_cm,
        mean_ez_v_cm,
        lambda_e_over_l,
        lambda_h_over_l,
        total_primaries,
        triggered_events,
        single_pixel_events,
        charge_shared_events,
        charge_shared_fraction_pct,
        compton_fraction_pct,
        mean_cce_pct,
        mean_cce_err_pct,
        peak_energy_kev: overall.peak_kev,
        peak_energy_err_kev,
        fwhm_kev: overall.fwhm_kev,
        fwhm_err_kev,
        resolution_pct: overall.resolution_pct,
        resolution_err_pct,
        tail_fraction_pct: overall.tail_fraction_pct,
        tail_fraction_err_pct,
        full_energy_tail_fraction_pct,
        doi_corrected_fwhm_kev,
        doi_corrected_resolution_pct,
        doi_retained_fraction_pct,
        fwhm_definition,
        tail_definition,
        cce_z_um,
        cce_total,
        cce_electron,
        cce_hole,
        ramo_phi_w,
        mca_energy_kev,
        mca_counts,
        mca_doi_counts,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn czt_3d_simulation_produces_compton_continuum_charge_sharing_and_small_pixel_improvement() {
        let base = Czt3dRequest {
            width_mm: 10.0,
            thickness_mm: 5.0,
            pixel_mm: 2.0,
            bias_v: -500.0,
            energy_kev: 661.657,
            irradiation: IrradiationSide::Cathode,
            events: 3000,
            cells: 12,
            ..Default::default()
        };
        let rep_planar = run_czt_3d_simulation(&Czt3dRequest {
            pixelated: false,
            ..base.clone()
        })
        .unwrap();
        let rep_pixel = run_czt_3d_simulation(&Czt3dRequest {
            pixelated: true,
            ..base
        })
        .unwrap();

        eprintln!("PLANAR:    {}", rep_planar.summary);
        eprintln!("PIXELATED: {}", rep_pixel.summary);

        // 1. Compton continuum must be genuinely populated (not 100% full-energy!)
        assert!(
            rep_pixel.compton_fraction_pct > 25.0 && rep_pixel.compton_fraction_pct < 85.0,
            "expected realistic Compton escape fraction at 662 keV, got {:.1}%",
            rep_pixel.compton_fraction_pct
        );
        // 2. Pixelated must show non-zero neighbor charge sharing (diffusion + multi-site Compton)
        assert!(
            rep_pixel.charge_shared_fraction_pct > 2.0,
            "expected non-zero charge sharing in pixelated CZT, got {:.1}%",
            rep_pixel.charge_shared_fraction_pct
        );
        // 3. Small-pixel effect: Phi_w(mid) ~ 0.080 vs 0.500 planar, higher CCE, narrower FWHM
        assert!(
            (rep_pixel.phi_w_mid - 0.0804).abs() < 0.005,
            "expected aligned Phi_w(mid) ~ 0.0804, got {:.4}",
            rep_pixel.phi_w_mid
        );
        assert!(
            rep_pixel.mean_cce_pct > rep_planar.mean_cce_pct + 10.0,
            "pixelated CCE ({:.1}%) should exceed planar ({:.1}%)",
            rep_pixel.mean_cce_pct,
            rep_planar.mean_cce_pct
        );
        // 4. FWHM must NOT be quantized to display bin width
        let display_bw = rep_pixel.mca_energy_kev[1] - rep_pixel.mca_energy_kev[0];
        let rem = (rep_pixel.fwhm_kev / display_bw).fract();
        assert!(
            rem > 1e-4 && rem < 1.0 - 1e-4 || rep_pixel.fwhm_kev < display_bw * 5.0,
            "FWHM {:.3} keV looks quantized to display bin {:.3} keV",
            rep_pixel.fwhm_kev,
            display_bw
        );
    }

    #[test]
    fn czt_3d_irradiation_direction_cathode_beats_anode_due_to_hole_trapping() {
        // 1. At 59.5 keV (Am-241), NIST XCOM gives mu_tot = 39.2 /cm (MFP = 0.255 mm << 2 mm pixel),
        //    so cathode vs anode irradiation cleanly isolates electron vs hole drift across Phi_w.
        let base59 = Czt3dRequest {
            width_mm: 10.0,
            thickness_mm: 5.0,
            pixel_mm: 2.0,
            pixelated: true,
            bias_v: -500.0,
            energy_kev: 59.5,
            events: 1500,
            cells: 10,
            trigger_threshold_kev: 5.0,
            ..Default::default()
        };
        let cath59 = run_czt_3d_simulation(&Czt3dRequest {
            irradiation: IrradiationSide::Cathode,
            ..base59.clone()
        })
        .unwrap();
        let anode59 = run_czt_3d_simulation(&Czt3dRequest {
            irradiation: IrradiationSide::Anode,
            ..base59
        })
        .unwrap();
        eprintln!(
            "59.5 keV Cathode CCE={:.2}%, Anode CCE={:.2}%",
            cath59.mean_cce_pct, anode59.mean_cce_pct
        );
        assert!(
            cath59.mean_cce_pct > anode59.mean_cce_pct + 20.0,
            "59.5 keV cathode irradiation CCE ({:.1}%) must strongly exceed anode irradiation ({:.1}%)",
            cath59.mean_cce_pct,
            anode59.mean_cce_pct
        );

        // 2. At 662 keV (MFP = 23.2 mm), cathode, side, and anode beams all penetrate to the
        //    central pixel and preserve the ordering Cathode >= Side >= Anode.
        let base662 = Czt3dRequest {
            width_mm: 10.0,
            thickness_mm: 5.0,
            pixel_mm: 2.0,
            pixelated: true,
            bias_v: -500.0,
            energy_kev: 661.657,
            events: 2000,
            cells: 10,
            ..Default::default()
        };
        let cath662 = run_czt_3d_simulation(&Czt3dRequest {
            irradiation: IrradiationSide::Cathode,
            ..base662.clone()
        })
        .unwrap();
        let side662 = run_czt_3d_simulation(&Czt3dRequest {
            irradiation: IrradiationSide::Side,
            ..base662.clone()
        })
        .unwrap();
        let anode662 = run_czt_3d_simulation(&Czt3dRequest {
            irradiation: IrradiationSide::Anode,
            ..base662
        })
        .unwrap();
        eprintln!(
            "662 keV Cathode CCE={:.2}%, Side CCE={:.2}%, Anode CCE={:.2}%",
            cath662.mean_cce_pct, side662.mean_cce_pct, anode662.mean_cce_pct
        );
        assert!(
            side662.triggered_events >= 1500
                && cath662.triggered_events >= 1500
                && anode662.triggered_events >= 1500,
            "662 keV cathode, side, and anode beams should all penetrate to the central pixel"
        );
        assert!(
            (cath662.mean_cce_pct - anode662.mean_cce_pct).abs() < 6.0
                && cath662.mean_cce_pct > 75.0
                && side662.mean_cce_pct > 75.0
                && anode662.mean_cce_pct > 75.0,
            "at 662 keV (MFP=23.2 mm >> 5 mm), all three directions should yield similar ~83% CCE"
        );
    }

    #[test]
    fn lucchetta_2022_redlen_czt_benchmark_and_li_2008_aspect_ratio_trend() {
        // Primary target: Lucchetta et al. (arXiv:2204.00475)
        // Redlen 20x20x15 mm^3, 8x8 pixels, 2.25 mm pad, 2.45 mm pitch, cathode -2500 V, 662 keV.
        // Pre-registered sensitivity scan: tau_e in [3, 5, 10] us, tau_h in [0.5, 1.0] us,
        // ENC in [200, 350] e-, plus paper-measured pedestal noise 15.4 keV FWHM (ENC=1409.5 e-).
        for &(tau_e, tau_h, enc, label) in &[
            (3.0, 0.5, 200.0, "pre-reg(tau_e=3,tau_h=0.5,ENC=200)"),
            (5.0, 0.5, 200.0, "pre-reg(tau_e=5,tau_h=0.5,ENC=200)"),
            (10.0, 0.5, 200.0, "pre-reg(tau_e=10,tau_h=0.5,ENC=200)"),
            (10.0, 1.0, 350.0, "pre-reg(tau_e=10,tau_h=1.0,ENC=350)"),
            (
                10.0,
                1.0,
                1409.5,
                "paper-pedestal(tau_e=10,tau_h=1.0,ENC=1409.5=15.4keV)",
            ),
        ] {
            let rep = run_czt_3d_simulation(&Czt3dRequest {
                material: "czt".to_string(),
                energy_kev: 661.657,
                width_mm: 20.0,
                thickness_mm: 15.0,
                pixel_mm: 2.25,
                pixel_pitch_mm: Some(2.45),
                pixelated: true,
                bias_v: -2500.0,
                irradiation: IrradiationSide::Cathode,
                events: 4000,
                cells: 12,
                tau_e_us: Some(tau_e),
                tau_h_us: Some(tau_h),
                mu_e_cm2_vs: Some(1000.0),
                mu_h_cm2_vs: Some(50.0),
                enc_electrons: enc,
                temperature_k: 298.15,
                bins: 120,
                trigger_threshold_kev: 20.0,
                single_pixel_only: true,
                doi_correction: true,
                doi_cathode_cut: 0.15,
                seed: 2026_1222,
                ..Default::default()
            })
            .unwrap();
            eprintln!(
                "LUCCHETTA [{label}]: Phi_w={:.4} | Raw R={:.2}% ({:.2} keV) | DOI R={:.2}% ({:.2} keV, ret={:.1}%) | Shared={:.1}%",
                rep.phi_w_mid,
                rep.resolution_pct,
                rep.fwhm_kev,
                rep.doi_corrected_resolution_pct.unwrap_or(0.0),
                rep.doi_corrected_fwhm_kev.unwrap_or(0.0),
                rep.doi_retained_fraction_pct.unwrap_or(0.0),
                rep.charge_shared_fraction_pct,
            );
            // Depth-corrected resolution must satisfy the pre-registered <= 3.0% interior pixel
            // benchmark across both the pre-registered ENC scan and the post-hoc 15.4 keV pedestal.
            let doi_r = rep.doi_corrected_resolution_pct.unwrap();
            assert!(
                doi_r <= 3.0,
                "Lucchetta [{label}] DOI resolution {doi_r:.2}% exceeds pre-registered 3.0% bound"
            );
        }

        // Secondary target: Li et al. (arXiv:0811.3201) Table 1
        // 20x20 mm^2 CZT, NCI-ASIC noise 1.5 keV FWHM (ENC = 137 e-), cathode 662 keV, DOI-corrected.
        let mut li_res = Vec::new();
        for &(thick_mm, pitch_mm, pad_mm, bias_v, mu_tau_e, meas_ave_pct, name) in &[
            (5.0, 2.5, 2.3, -1100.0, 4.3e-3, 1.53, "0.5cm_2.5mm_Orbotech"),
            (5.0, 1.8, 1.6, -2000.0, 4.3e-3, 1.08, "0.5cm_1.8mm_eVProd"),
            (
                7.5,
                2.5,
                2.3,
                -2000.0,
                3.6e-3,
                0.92,
                "0.75cm_2.5mm_Orbotech",
            ),
            (10.0, 2.5, 2.3, -1800.0, 2.1e-2, 0.79, "1.0cm_2.5mm_eVProd"),
        ] {
            let tau_e_us = (mu_tau_e / 1000.0) * 1e6;
            let rep = run_czt_3d_simulation(&Czt3dRequest {
                material: "czt".to_string(),
                energy_kev: 661.657,
                width_mm: 20.0,
                thickness_mm: thick_mm,
                pixel_mm: pad_mm,
                pixel_pitch_mm: Some(pitch_mm),
                pixelated: true,
                bias_v,
                irradiation: IrradiationSide::Cathode,
                events: 4000,
                cells: 12,
                tau_e_us: Some(tau_e_us),
                tau_h_us: Some(1.0), // mu_h*tau_h = 5e-5 cm^2/V from Li et al. §I
                mu_e_cm2_vs: Some(1000.0),
                mu_h_cm2_vs: Some(50.0),
                enc_electrons: 137.0, // 1.5 keV FWHM NCI-ASIC noise from Li et al. §II.A
                temperature_k: 295.15,
                bins: 120,
                trigger_threshold_kev: 15.0,
                single_pixel_only: true,
                doi_correction: true,
                doi_cathode_cut: 0.15,
                seed: 2026_1222,
                ..Default::default()
            })
            .unwrap();
            let doi_r = rep.doi_corrected_resolution_pct.unwrap();
            eprintln!(
                "LI2008 [{name}] L/p={:.2}: Phi_w={:.4} | Raw R={:.2}% | DOI R={:.2}% (meas ave {meas_ave_pct:.2}%)",
                thick_mm / pitch_mm,
                rep.phi_w_mid,
                rep.resolution_pct,
                doi_r
            );
            li_res.push((name, thick_mm / pitch_mm, rep.resolution_pct, doi_r));
        }
        // Small-pixel aspect-ratio trend: thickest/highest L/pitch (1.0 cm / 2.5 mm = 4.0)
        // must have better resolution than thinnest/lowest L/pitch (0.5 cm / 2.5 mm = 2.0).
        assert!(
            li_res[3].3 < li_res[0].3,
            "Li 2008 trend: L/p=4.0 DOI R ({:.2}%) should improve over L/p=2.0 ({:.2}%)",
            li_res[3].3,
            li_res[0].3
        );
    }

    #[test]
    fn czt_3d_mesh_convergence_across_three_aligned_densities() {
        let mut results = Vec::new();
        for &n in &[10usize, 15, 20] {
            let rep = run_czt_3d_simulation(&Czt3dRequest {
                width_mm: 10.0,
                thickness_mm: 5.0,
                pixel_mm: 2.0,
                pixelated: true,
                bias_v: -500.0,
                energy_kev: 661.657,
                irradiation: IrradiationSide::Cathode,
                events: 4000,
                cells: n,
                seed: 2026_1222,
                ..Default::default()
            })
            .unwrap();
            eprintln!(
                "CONV n={n:2}: Phi_w={:.5} | CCE={:.2}+/-{:.2}% | Peak={:.2}+/-{:.2} keV | FWHM={:.2}+/-{:.2} keV ({:.2}%) | Tail={:.2}+/-{:.2}% | FE_tail={:.2}% | Shared={:.1}%",
                rep.phi_w_mid,
                rep.mean_cce_pct,
                rep.mean_cce_err_pct,
                rep.peak_energy_kev,
                rep.peak_energy_err_kev,
                rep.fwhm_kev,
                rep.fwhm_err_kev,
                rep.resolution_pct,
                rep.tail_fraction_pct,
                rep.tail_fraction_err_pct,
                rep.full_energy_tail_fraction_pct,
                rep.charge_shared_fraction_pct,
            );
            results.push(rep);
        }
        // Aligned meshes must stabilize Phi_w, CCE, and peak across n=10, 15, 20
        let d_cce = (results[2].mean_cce_pct - results[0].mean_cce_pct).abs();
        let d_peak = (results[2].peak_energy_kev - results[0].peak_energy_kev).abs();
        assert!(
            d_cce < 2.5,
            "CCE drift across n=10..20 should be < 2.5 pct pts, got {d_cce:.2}"
        );
        assert!(
            d_peak < 6.0,
            "Peak drift across n=10..20 should be < 6 keV, got {d_peak:.2}"
        );
    }

    #[test]
    fn b4_czt_stepwise_physics_ablation_li2008_and_unified_lucchetta() {
        // 0. Sanity check CR-RC^4 ballistic deficit shaper convolution
        let delta_peak = cr_rc4_shaped_peak(&[(0.0, 1.0)], 1.0e-6);
        assert!(
            (delta_peak - 1.0).abs() < 1e-4,
            "CR-RC^4 delta peak expected 1.0, got {delta_peak:.6}"
        );
        // Uniform current pulse of duration T = 0.6 * tau_s must exhibit ~1-3% ballistic deficit
        let n_st = 32usize;
        let rect: Vec<(f64, f64)> = (0..n_st)
            .map(|i| {
                (
                    (i as f64 + 0.5) / (n_st as f64) * 0.6e-6,
                    1.0 / (n_st as f64),
                )
            })
            .collect();
        let rect_peak = cr_rc4_shaped_peak(&rect, 1.0e-6);
        assert!(
            rect_peak > 0.94 && rect_peak < 0.995,
            "CR-RC^4 rectangular pulse (T=0.6 tau_s) peak expected in (0.94, 0.995), got {rect_peak:.5}"
        );

        // 1. Li et al. (arXiv:0811.3201) step-by-step physics ablation in keV (all 4 detectors):
        // Bare ASIC = 1.3 keV FWHM (ENC_0 = 119.0 e- at w = 4.64 eV), I_leak = 0.35 nA/pixel @ -1500 V
        // (scaled linearly with |V| -> 0.257 nA @ -1100 V, 0.467 nA @ -2000 V, 0.420 nA @ -1800 V;
        // Li 2008 Fig. 3b: ~0.5 nA max @ -2500 V), shaping tau_s = 1.0 us (§III.B), gap = 0.20 mm.
        eprintln!("\n=== B4 STEP-BY-STEP PHYSICS ABLATION: Li et al. 2008 (arXiv:0811.3201) ===");
        struct LiConfig {
            thick_mm: f64,
            pitch_mm: f64,
            pad_mm: f64,
            bias_v: f64,
            mu_tau_e: f64,
            meas_ave: f64,
            meas_best: f64,
            name: &'static str,
        }
        let li_configs = [
            LiConfig {
                thick_mm: 5.0,
                pitch_mm: 2.5,
                pad_mm: 2.3,
                bias_v: -1100.0,
                mu_tau_e: 4.3e-3,
                meas_ave: 1.53,
                meas_best: 1.28,
                name: "0.5cm_2.5mm_Orbotech",
            },
            LiConfig {
                thick_mm: 5.0,
                pitch_mm: 1.8,
                pad_mm: 1.6,
                bias_v: -2000.0,
                mu_tau_e: 4.3e-3,
                meas_ave: 1.08,
                meas_best: 1.08,
                name: "0.5cm_1.8mm_eVProd",
            },
            LiConfig {
                thick_mm: 7.5,
                pitch_mm: 2.5,
                pad_mm: 2.3,
                bias_v: -2000.0,
                mu_tau_e: 3.6e-3,
                meas_ave: 0.92,
                meas_best: 0.73,
                name: "0.75cm_2.5mm_Orbotech",
            },
            LiConfig {
                thick_mm: 10.0,
                pitch_mm: 2.5,
                pad_mm: 2.3,
                bias_v: -1800.0,
                mu_tau_e: 2.1e-2,
                meas_ave: 0.79,
                meas_best: 0.61,
                name: "1.0cm_2.5mm_eVProd",
            },
        ];
        let mut full_li_res = Vec::new();
        for cfg in &li_configs {
            let LiConfig {
                thick_mm,
                pitch_mm,
                pad_mm,
                bias_v,
                mu_tau_e,
                meas_ave,
                meas_best,
                name,
            } = *cfg;
            let tau_e_us = (mu_tau_e / 1000.0) * 1e6;
            let i_leak_na = 0.35 * (bias_v.abs() / 1500.0);
            let n_pix = (20.0_f64 / pitch_mm).round().powi(2);
            // Planar cathode shot noise from N_pix * I_leak at 1 us (plus 1.2x bare ASIC noise)
            let enc_cath_phys = (119.0_f64 * 1.2)
                .hypot((0.924 * (n_pix * i_leak_na * 1e-9) * 1.0e-6 / 1.602_176_634e-19).sqrt());

            let make_req =
                |leak: f64, cath_enc: Option<f64>, tau_s: Option<f64>, gap_loss: bool| {
                    Czt3dRequest {
                        material: "czt".to_string(),
                        energy_kev: 661.657,
                        width_mm: 20.0,
                        thickness_mm: thick_mm,
                        pixel_mm: pad_mm,
                        pixel_pitch_mm: Some(pitch_mm),
                        pixelated: true,
                        bias_v,
                        irradiation: IrradiationSide::Cathode,
                        events: 2000,
                        cells: 12,
                        tau_e_us: Some(tau_e_us),
                        tau_h_us: Some(1.0),
                        mu_e_cm2_vs: Some(1000.0),
                        mu_h_cm2_vs: Some(50.0),
                        enc_electrons: 119.0, // bare NCI-ASIC 1.3 keV FWHM (Li 2008 §II.A)
                        temperature_k: 295.15,
                        bins: 120,
                        trigger_threshold_kev: 15.0,
                        single_pixel_only: true,
                        doi_correction: true,
                        doi_cathode_cut: 0.15,
                        leakage_current_na: leak,
                        cathode_enc_electrons: cath_enc,
                        shaping_time_us: tau_s,
                        inter_pixel_gap_loss: gap_loss,
                        seed: 2026_1222,
                    }
                };

            let r0 = run_czt_3d_simulation(&make_req(0.0, Some(119.0 * 1.2), None, false)).unwrap();
            let r1 = run_czt_3d_simulation(&make_req(i_leak_na, Some(119.0 * 1.2), None, false))
                .unwrap();
            let r2 = run_czt_3d_simulation(&make_req(i_leak_na, Some(enc_cath_phys), None, false))
                .unwrap();
            let r3 =
                run_czt_3d_simulation(&make_req(i_leak_na, Some(enc_cath_phys), Some(1.0), false))
                    .unwrap();
            let r4 =
                run_czt_3d_simulation(&make_req(i_leak_na, Some(enc_cath_phys), Some(1.0), true))
                    .unwrap();

            let f0 = r0.doi_corrected_fwhm_kev.unwrap();
            let f1 = r1.doi_corrected_fwhm_kev.unwrap();
            let f2 = r2.doi_corrected_fwhm_kev.unwrap();
            let f3 = r3.doi_corrected_fwhm_kev.unwrap();
            let f4 = r4.doi_corrected_fwhm_kev.unwrap();
            let p4 = r4.doi_corrected_resolution_pct.unwrap();
            eprintln!(
                "LI [{name:21}] I_leak={i_leak_na:.2}nA ENC_c={enc_cath_phys:.0}e-: \
                 base={f0:.2}keV | +leak={f1:.2} ({:+.2}) | +cath={f2:.2} ({:+.2}) | \
                 +shape1us={f3:.2} ({:+.2}) | +gap={f4:.2}keV ({:+.2}) => {p4:.2}% \
                 [meas best={meas_best:.2}%, ave={meas_ave:.2}%]",
                f1 - f0,
                f2 - f1,
                f3 - f2,
                f4 - f3
            );
            full_li_res.push(p4);
        }
        // Aspect-ratio trend must remain strictly preserved under the unified model
        assert!(
            full_li_res[3] < full_li_res[0],
            "Unified model Li 2008 trend failed: 1.0cm ({:.2}%) >= 0.5cm ({:.2}%)",
            full_li_res[3],
            full_li_res[0]
        );

        // 2. Apply the EXACT SAME unified physics model to Lucchetta et al. (arXiv:2204.00475):
        // Redlen 20x20x15 mm^3, 2.25 mm pad, 2.45 mm pitch (0.20 mm gap), -2500 V,
        // VATA450.3 slow shaper tau_s = 4.0 us (Table 1), Redlen bulk I_leak = 0.30 nA/pixel,
        // unsteered gap loss = true (floating steering-grid baseline, Appendix B).
        eprintln!("\n=== B4 UNIFIED MODEL CHECK: Lucchetta et al. 2022 (arXiv:2204.00475) ===");
        for &(enc, cath_enc_opt, label) in &[
            (200.0, None, "pre-reg(ENC=200, planar-cath-shot)"),
            (350.0, None, "pre-reg(ENC=350, planar-cath-shot)"),
            (1409.5, None, "paper-pedestal(15.4keV, planar-cath-shot)"),
            (
                1409.5,
                Some(3060.0),
                "paper-pedestal(15.4keV, FWHM_z=1.8mm cath)",
            ),
        ] {
            let rep = run_czt_3d_simulation(&Czt3dRequest {
                material: "czt".to_string(),
                energy_kev: 661.657,
                width_mm: 20.0,
                thickness_mm: 15.0,
                pixel_mm: 2.25,
                pixel_pitch_mm: Some(2.45),
                pixelated: true,
                bias_v: -2500.0,
                irradiation: IrradiationSide::Cathode,
                events: 4000,
                cells: 12,
                tau_e_us: Some(10.0),
                tau_h_us: Some(1.0),
                mu_e_cm2_vs: Some(1000.0),
                mu_h_cm2_vs: Some(50.0),
                enc_electrons: enc,
                temperature_k: 298.15,
                bins: 120,
                trigger_threshold_kev: 20.0,
                single_pixel_only: true,
                doi_correction: true,
                doi_cathode_cut: 0.15,
                leakage_current_na: 0.30,
                cathode_enc_electrons: cath_enc_opt,
                shaping_time_us: Some(4.0),
                inter_pixel_gap_loss: true,
                seed: 2026_1222,
            })
            .unwrap();
            let doi_r = rep.doi_corrected_resolution_pct.unwrap();
            let doi_kev = rep.doi_corrected_fwhm_kev.unwrap();
            eprintln!(
                "LUCCHETTA-UNIFIED [{label}]: Phi_w={:.4} | Raw={:.2}% ({:.2}keV) | DOI={doi_r:.2}% ({doi_kev:.2}keV, ret={:.1}%)",
                rep.phi_w_mid,
                rep.resolution_pct,
                rep.fwhm_kev,
                rep.doi_retained_fraction_pct.unwrap_or(0.0),
            );
            assert!(
                doi_r <= 3.0,
                "Unified Lucchetta [{label}] DOI resolution {doi_r:.2}% exceeds 3.0%"
            );
        }
    }
}
