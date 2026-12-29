/// maps [`CoincConfig`] onto the `df-daq` TDC / M-of-N+veto trigger
/// engine (multi-channel muon-detector readout timing models).
pub mod tdc_bridge;
pub mod tomography;

use df_catalog::Catalog;
use df_core::{Rng, TabulatedCurve};
use serde::{Deserialize, Serialize};
use std::f64::consts::{PI, TAU};
pub use tomography::{
    accumulate_voxel_path_cm, build_rms_vs_z_curve, compute_poca_3d, highland_muon_theta0_mrad,
    highland_theta0_from_rad_thickness, highland_theta0_rad, ray_aabb_segment, sample_planar_mcs,
    HardwareReadoutReport, MaterialScatteringPoint, TomographyMaterial, TomographyReport,
    VoxelPocaVolume, MUON_MASS_MEV,
};

/// Speed of light in vacuum [mm/ns].
pub const C_MM_PER_NS: f64 = 299.792_458;
const FWHM_FACTOR: f64 = 2.354_820_045;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoincMode {
    MuonHodoscope,
    /// serde kebab-case would give "pet511"; keep it readable for old saved runs.
    #[serde(rename = "pet-511", alias = "pet511")]
    Pet511,
    MuonTomography,
}

impl CoincMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "muon" | "muon-hodoscope" | "hodoscope" => Ok(Self::MuonHodoscope),
            "pet" | "pet-511" | "pet511" => Ok(Self::Pet511),
            "tomography" | "muon-tomography" | "muon_tomography" | "scattering" => {
                Ok(Self::MuonTomography)
            }
            other => Err(format!(
                "Unknown coincidence mode '{other}' (use muon-hodoscope | pet-511 | muon-tomography)"
            )),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MuonHodoscope => "muon-hodoscope",
            Self::Pet511 => "pet-511",
            Self::MuonTomography => "muon-tomography",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DiscriminatorKind {
    Cfd,
    LeadingEdge,
}

impl DiscriminatorKind {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "cfd" => Ok(Self::Cfd),
            "le" | "leading-edge" | "leading_edge" => Ok(Self::LeadingEdge),
            other => Err(format!(
                "Unknown discriminator '{other}' (use cfd | leading-edge)"
            )),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoincConfig {
    pub mode: CoincMode,
    pub events: usize,
    pub seed: u64,
    pub scintillator_id: String,
    pub sensor_id: String,
    /// Detector face dimensions \[mm\].
    pub det_x_mm: f64,
    pub det_y_mm: f64,
    pub det_thick_mm: f64,
    /// Center-to-center plane separation along Z \[mm\].
    pub separation_mm: f64,
    /// Source offset along LOR toward Ch2 \[mm\] (used in PET mode).
    pub source_offset_mm: f64,
    /// Hardware coincidence gate half-window |t2 - t1| <= window_ns \[ns\].
    pub coincidence_window_ns: f64,
    pub discriminator: DiscriminatorKind,
    /// Discriminator threshold \[mV\].
    pub threshold_mv: f64,
    /// Energy gate minimum \[keV\] (0 = disabled).
    pub energy_min_kev: f64,
    /// Uncorrelated background / dark singles rate per channel \[Hz\].
    pub background_rate_hz: f64,
    /// Front-end TIA transimpedance gain \[Ohm\] used to map charge -> pulse mV.
    pub rf_ohm: f64,
    /// Optical light collection efficiency per channel (0..1].
    pub light_collection_eff: f64,
    /// Number of TOF histogram bins.
    pub tof_bins: usize,
    /// Number of stacked detector planes (2 for PET pair / 2-fold hodoscope, 3 for 3-fold muon telescope).
    #[serde(default = "default_n_planes")]
    pub n_planes: usize,
    /// Positron source activity \[Bq\] used for physical PET singles and true rate R_true.
    #[serde(default = "default_source_activity_bq")]
    pub source_activity_bq: f64,
    /// Vertical cosmic muon intensity I0 [cm^-2 min^-1 sr^-1], I(θ) = I0 cos²θ. Default 0.42 =
    /// PDG 2022 sec. 30.3.1 (70 m^-2 s^-1 sr^-1 above 1 GeV/c at sea level; benchmark l).
    #[serde(default = "default_muon_flux")]
    pub muon_flux_cm2_min_sr: f64,
    /// Readout amplifier / digitizer voltage rail \[mV\] (pulses above rail_mv clip).
    #[serde(default = "default_rail_mv")]
    pub rail_mv: f64,
    /// Target slab material for cosmic muon scattering tomography.
    #[serde(default)]
    pub target_material: TomographyMaterial,
    /// Target slab thickness along Z \[mm\] for muon scattering tomography.
    #[serde(default = "default_target_thick_mm")]
    pub target_thick_mm: f64,
    /// Representative cosmic muon momentum \[MeV/c\] used in PDG Highland MCS.
    #[serde(default = "default_muon_momentum_mev_c")]
    pub muon_momentum_mev_c: f64,
    /// Intra-pair spacing between U1-U2 and L1-L2 tracker planes \[mm\].
    #[serde(default = "default_tracker_spacing_mm")]
    pub tracker_spacing_mm: f64,
    /// Fast comparator propagation delay \[ns\] (e.g. TLV3601/TLV3501).
    #[serde(default = "default_comparator_delay_ns")]
    pub comparator_prop_delay_ns: f64,
    /// Standard deviation \[ns\] of the single-photon optical transit time (emission → sensor
    /// face, standard end-readout geometry; from `df-optics` `SimResult::transit_hist`). Added in
    /// quadrature as σ/√N_pe. 0 (default) = instantaneous optics, i.e. the previous result.
    #[serde(default)]
    pub optical_transit_sigma_ns: f64,
    /// Monostable pulse-stretcher output width \[ns\] feeding the hardware AND gate.
    #[serde(default = "default_pulse_stretch_ns")]
    pub pulse_stretch_ns: f64,
    /// Minimum overlap width \[ns\] required by the hardware AND gate (e.g. SN74LVC1G08).
    #[serde(default = "default_min_and_overlap_ns")]
    pub min_and_overlap_ns: f64,
    /// MCU timer capture + ISR dead-time latency \[us\] (e.g. STM32 timer capture).
    #[serde(default = "default_mcu_capture_latency_us")]
    pub mcu_capture_latency_us: f64,
    /// Optional embedded high-Z target block material inside the tomography inspection volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedded_material: Option<TomographyMaterial>,
    /// Embedded block center `[cx, cy, cz]` \[mm\] inside the inspection volume.
    #[serde(default = "default_embedded_center_mm")]
    pub embedded_center_mm: [f64; 3],
    /// Embedded block dimensions `[sx, sy, sz]` \[mm\].
    #[serde(default = "default_embedded_size_mm")]
    pub embedded_size_mm: [f64; 3],
    /// 3D PoCA voxel grid dimensions `[nx, ny, nz]`.
    #[serde(default = "default_voxel_dims")]
    pub voxel_dims: [usize; 3],
}

fn default_n_planes() -> usize {
    2
}

fn default_source_activity_bq() -> f64 {
    370_000.0
}

fn default_muon_flux() -> f64 {
    PDG_VERTICAL_MUON_INTENSITY_CM2_MIN_SR
}

fn default_rail_mv() -> f64 {
    3300.0
}

fn default_target_thick_mm() -> f64 {
    50.0
}

/// 3 GeV/c: PDG 2022 sec. 30.3.1 says the cos²θ zenith distribution is characteristic of
/// E ≈ 3 GeV; the mean muon energy at the ground is ≈ 4 GeV (the Geant4 "Cosmic-Muon" source).
/// One momentum for every track, no spectrum (benchmark l5).
fn default_muon_momentum_mev_c() -> f64 {
    3000.0
}

fn default_tracker_spacing_mm() -> f64 {
    120.0
}

fn default_comparator_delay_ns() -> f64 {
    4.5
}

fn default_pulse_stretch_ns() -> f64 {
    25.0
}

fn default_min_and_overlap_ns() -> f64 {
    2.5
}

fn default_mcu_capture_latency_us() -> f64 {
    2.5
}

fn default_embedded_center_mm() -> [f64; 3] {
    [0.0, 0.0, 0.0]
}

fn default_embedded_size_mm() -> [f64; 3] {
    [60.0, 60.0, 60.0]
}

fn default_voxel_dims() -> [usize; 3] {
    [16, 16, 12]
}

impl CoincConfig {
    pub fn default_muon_hodoscope() -> Self {
        Self {
            mode: CoincMode::MuonHodoscope,
            events: 10_000,
            seed: 2026,
            scintillator_id: "scint.ej200".to_string(),
            sensor_id: "hamamatsu.r9880u_110".to_string(),
            det_x_mm: 100.0,
            det_y_mm: 100.0,
            det_thick_mm: 10.0,
            separation_mm: 300.0,
            source_offset_mm: 0.0,
            coincidence_window_ns: 20.0,
            discriminator: DiscriminatorKind::LeadingEdge,
            threshold_mv: 25.0,
            energy_min_kev: 200.0,
            background_rate_hz: 250.0,
            rf_ohm: 50.0,
            light_collection_eff: 0.30,
            tof_bins: 60,
            n_planes: 2,
            source_activity_bq: 370_000.0,
            muon_flux_cm2_min_sr: PDG_VERTICAL_MUON_INTENSITY_CM2_MIN_SR,
            rail_mv: 3300.0,
            target_material: TomographyMaterial::Pb,
            target_thick_mm: 50.0,
            muon_momentum_mev_c: 3000.0,
            tracker_spacing_mm: 120.0,
            comparator_prop_delay_ns: 4.5,
            optical_transit_sigma_ns: 0.0,
            pulse_stretch_ns: 25.0,
            min_and_overlap_ns: 2.5,
            mcu_capture_latency_us: 2.5,
            embedded_material: None,
            embedded_center_mm: [0.0, 0.0, 0.0],
            embedded_size_mm: [60.0, 60.0, 60.0],
            voxel_dims: [16, 16, 12],
        }
    }

    pub fn default_pet_511() -> Self {
        Self {
            mode: CoincMode::Pet511,
            events: 10_000,
            seed: 2026,
            scintillator_id: "scint.lyso_ce".to_string(),
            sensor_id: "hamamatsu.s14160_3050hs".to_string(),
            det_x_mm: 3.0,
            det_y_mm: 3.0,
            det_thick_mm: 20.0,
            separation_mm: 200.0,
            source_offset_mm: 0.0,
            coincidence_window_ns: 3.0,
            discriminator: DiscriminatorKind::Cfd,
            threshold_mv: 30.0,
            energy_min_kev: 400.0,
            background_rate_hz: 5_000.0,
            rf_ohm: 150.0,
            light_collection_eff: 0.45,
            tof_bins: 60,
            n_planes: 2,
            source_activity_bq: 370_000.0,
            muon_flux_cm2_min_sr: PDG_VERTICAL_MUON_INTENSITY_CM2_MIN_SR,
            rail_mv: 3300.0,
            target_material: TomographyMaterial::Pb,
            target_thick_mm: 50.0,
            muon_momentum_mev_c: 3000.0,
            tracker_spacing_mm: 120.0,
            comparator_prop_delay_ns: 4.5,
            optical_transit_sigma_ns: 0.0,
            pulse_stretch_ns: 25.0,
            min_and_overlap_ns: 2.5,
            mcu_capture_latency_us: 2.5,
            embedded_material: None,
            embedded_center_mm: [0.0, 0.0, 0.0],
            embedded_size_mm: [60.0, 60.0, 60.0],
            voxel_dims: [16, 16, 12],
        }
    }

    pub fn default_muon_tomography() -> Self {
        Self {
            mode: CoincMode::MuonTomography,
            events: 10_000,
            seed: 2026,
            scintillator_id: "scint.ej200".to_string(),
            sensor_id: "hamamatsu.r9880u_110".to_string(),
            det_x_mm: 200.0,
            det_y_mm: 200.0,
            det_thick_mm: 10.0,
            separation_mm: 200.0,
            source_offset_mm: 0.0,
            coincidence_window_ns: 25.0,
            discriminator: DiscriminatorKind::LeadingEdge,
            threshold_mv: 25.0,
            energy_min_kev: 200.0,
            background_rate_hz: 250.0,
            rf_ohm: 50.0,
            light_collection_eff: 0.30,
            tof_bins: 60,
            n_planes: 4,
            source_activity_bq: 0.0,
            muon_flux_cm2_min_sr: PDG_VERTICAL_MUON_INTENSITY_CM2_MIN_SR,
            rail_mv: 3300.0,
            target_material: TomographyMaterial::Pb,
            target_thick_mm: 50.0,
            muon_momentum_mev_c: 3000.0,
            tracker_spacing_mm: 120.0,
            comparator_prop_delay_ns: 4.5,
            optical_transit_sigma_ns: 0.0,
            pulse_stretch_ns: 25.0,
            min_and_overlap_ns: 2.5,
            mcu_capture_latency_us: 2.5,
            embedded_material: None,
            embedded_center_mm: [0.0, 0.0, 0.0],
            embedded_size_mm: [60.0, 60.0, 60.0],
            voxel_dims: [16, 16, 12],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TofFit {
    pub mean_dt_ns: f64,
    pub sigma_ns: f64,
    pub fwhm_ns: f64,
    pub fwhm_ps: f64,
    pub lor_spatial_fwhm_mm: f64,
    pub amplitude: f64,
    pub r_squared: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoincGeometryMetrics {
    pub n_planes: usize,
    pub det_x_mm: f64,
    pub det_y_mm: f64,
    pub det_thick_mm: f64,
    pub separation_mm: f64,
    pub source_offset_mm: f64,
    pub solid_angle_det1_sr: f64,
    pub solid_angle_det2_sr: f64,
    pub solid_angle_coinc_sr: f64,
    pub solid_angle_fraction_pct: f64,
    pub geometric_factor_cm2_sr: f64,
    pub r1_singles_hz: f64,
    pub r2_singles_hz: f64,
    pub r_true_hz: f64,
    pub r_acc_hz: f64,
    pub true_to_random_ratio: f64,
    pub necr_hz: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoincReport {
    pub mode: CoincMode,
    pub discriminator: DiscriminatorKind,
    pub scintillator_id: String,
    pub sensor_id: String,
    pub total_primaries: usize,
    pub geometric_pairs: usize,
    pub ch1_triggers: usize,
    pub ch2_triggers: usize,
    pub true_coincidences: usize,
    pub accidental_coincidences: usize,
    pub geometric_acceptance_pct: f64,
    pub coincidence_efficiency_pct: f64,
    pub analytic_random_rate_hz: f64,
    pub expected_dt_ns: f64,
    pub mean_ch1_mv: f64,
    pub mean_ch2_mv: f64,
    #[serde(default)]
    pub clipped_pulses: usize,
    #[serde(default)]
    pub rail_mv: f64,
    pub geometry: CoincGeometryMetrics,
    pub tof_bin_centers_ns: Vec<f64>,
    pub tof_counts: Vec<u32>,
    pub tof_fit_curve: Vec<f64>,
    pub tof_fit: Option<TofFit>,
    /// Sampled (ch1_mv, ch2_mv, dt_ns, is_accidental) points for scatter plot (max 300).
    pub scatter_sample: Vec<[f64; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tomography: Option<TomographyReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hardware_readout: Option<HardwareReadoutReport>,
    pub advisories: Vec<String>,
}

/// Exact solid angle \[sr\] subtended by a centered rectangle (a x b) at perpendicular distance d.
pub fn rect_solid_angle_sr(a_mm: f64, b_mm: f64, dist_mm: f64) -> f64 {
    let a = a_mm.max(0.0);
    let b = b_mm.max(0.0);
    let d = dist_mm.max(1e-6);
    if a <= 0.0 || b <= 0.0 {
        return 0.0;
    }
    let denom = 2.0 * d * (4.0 * d * d + a * a + b * b).sqrt();
    4.0 * ((a * b) / denom).atan()
}

/// PDG 2022 sec. 30.3.1: vertical muon intensity above 1 GeV/c at sea level ≈ 70 m⁻² s⁻¹ sr⁻¹
/// (recent measurements 10–15 % lower) = 0.42 cm⁻² min⁻¹ sr⁻¹.
pub const PDG_VERTICAL_MUON_INTENSITY_CM2_MIN_SR: f64 = 0.42;

/// Zenith cosine of a cosmic muon track crossing a horizontal paddle. With I(θ) = I0 cos²θ the
/// tracks crossing a plane carry one more cos θ (projected area): dN ∝ cos³θ dΩ, so
/// F(c) = c⁴ and cos θ = u^(1/4) (benchmark l3).
pub fn sample_cosmic_cos_theta(rng: &mut Rng) -> f64 {
    rng.next_f64().max(1e-6).sqrt().sqrt()
}

/// Analytical random coincidence rate R_acc = 2 * tau_w * R1 * R2 \[Hz\]. Window definition: a pair is
/// coincident when |t1 - t2| <= tau_w (`coincidence_window_ns`); valid for R * tau_w << 1, exact form
/// R1 (1 - exp(-2 tau_w R2)) (benchmark m).
pub fn analytic_random_coincidence_hz(window_ns: f64, r1_hz: f64, r2_hz: f64) -> f64 {
    2.0 * (window_ns.max(0.0) * 1e-9) * r1_hz.max(0.0) * r2_hz.max(0.0)
}

/// Analytical 3-fold random coincidence rate R_acc,3 = 3 * tau_w^2 * R1 * R2 * R3 \[Hz\], with the
/// same window definition as the 2-fold rate (every pair |dt| <= tau_w). Was 3 (2 tau_w)^2, four
/// times too high (benchmark m3).
pub fn analytic_triple_random_hz(window_ns: f64, r1_hz: f64, r2_hz: f64, r3_hz: f64) -> f64 {
    let w = window_ns.max(0.0) * 1e-9;
    3.0 * w * w * r1_hz.max(0.0) * r2_hz.max(0.0) * r3_hz.max(0.0)
}

fn fit_tof_histogram(centers: &[f64], counts: &[u32]) -> (Option<TofFit>, Vec<f64>) {
    let n = centers.len();
    if n < 5 {
        return (None, vec![0.0; n]);
    }
    let ys: Vec<f64> = counts.iter().map(|&c| f64::from(c)).collect();
    let total: f64 = ys.iter().sum();
    if total < 20.0 {
        return (None, vec![0.0; n]);
    }

    let (peak_idx, &max_c) = counts
        .iter()
        .enumerate()
        .max_by_key(|(_, &c)| c)
        .unwrap_or((0, &0));
    if max_c < 3 {
        return (None, vec![0.0; n]);
    }

    let bw = (centers[1] - centers[0]).abs().max(1e-6);
    // Estimate flat accidental background from outer 10% sidebands
    let sb = (n / 10).max(1);
    let mut sb_vals: Vec<f64> = ys[..sb]
        .iter()
        .chain(ys[n - sb..].iter())
        .copied()
        .collect();
    sb_vals.sort_by(|a, b| a.total_cmp(b));
    let mut bg = sb_vals[sb_vals.len() / 2].max(0.0);
    if bg >= f64::from(max_c) * 0.85 {
        bg = 0.0;
    }

    // Unbiased initial centroid & FWHM-based sigma from background-subtracted prominence
    let peak_prom = (f64::from(max_c) - bg).max(1.0);
    let half_lvl = bg + 0.5 * peak_prom;
    let mut left_idx = peak_idx;
    while left_idx > 0 && ys[left_idx] >= half_lvl {
        left_idx -= 1;
    }
    let mut right_idx = peak_idx;
    while right_idx + 1 < n && ys[right_idx] >= half_lvl {
        right_idx += 1;
    }
    let fwhm_est = ((centers[right_idx] - centers[left_idx]).abs()).max(bw * 1.2);
    let mut sigma = (fwhm_est / FWHM_FACTOR).max(bw * 0.45);

    // Initial centroid over +/- 2.5*sigma around peak
    let win_rad = (2.5 * sigma).max(3.0 * bw);
    let mut wsum = 0.0;
    let mut mu = centers[peak_idx];
    let mut m_acc = 0.0;
    for i in 0..n {
        if (centers[i] - centers[peak_idx]).abs() <= win_rad {
            let w = (ys[i] - bg).max(0.0);
            wsum += w;
            m_acc += w * centers[i];
        }
    }
    if wsum > 0.0 {
        mu = m_acc / wsum;
    }

    // Variable-projection helper: exact linear OLS for (amp, bg) given (mu, sigma)
    let eval_sse = |m: f64, s: f64| -> (f64, f64, f64) {
        let nf = n as f64;
        let mut sum_g = 0.0;
        let mut sum_gg = 0.0;
        let mut sum_y = 0.0;
        let mut sum_gy = 0.0;
        for i in 0..n {
            let g = (-0.5 * ((centers[i] - m) / s).powi(2)).exp();
            let y = ys[i];
            sum_g += g;
            sum_gg += g * g;
            sum_y += y;
            sum_gy += g * y;
        }
        let det = nf * sum_gg - sum_g * sum_g;
        let (amp, b0) = if det.abs() > 1e-12 {
            let b_raw = (sum_gg * sum_y - sum_g * sum_gy) / det;
            let b_clamped = b_raw.clamp(0.0, f64::from(max_c) * 0.8);
            let a_clamped = if sum_gg > 1e-12 {
                ((sum_gy - b_clamped * sum_g) / sum_gg).max(0.0)
            } else {
                peak_prom
            };
            (a_clamped, b_clamped)
        } else {
            (peak_prom, bg)
        };
        let mut sse = 0.0;
        for i in 0..n {
            let pred = b0 + amp * (-0.5 * ((centers[i] - m) / s).powi(2)).exp();
            sse += (ys[i] - pred).powi(2);
        }
        (sse, amp, b0)
    };

    let (mut best_sse, mut amp, mut best_bg) = eval_sse(mu, sigma);
    let mut step_m = bw * 0.8;
    let mut step_s = sigma * 0.25;
    let x_lo = centers[0];
    let x_hi = centers[n - 1];
    let s_lo = bw * 0.35;
    let s_hi = (x_hi - x_lo).abs().max(bw * 2.0);

    for _ in 0..36 {
        let mut improved = false;
        for &(dm, ds) in &[
            (step_m, 0.0),
            (-step_m, 0.0),
            (0.0, step_s),
            (0.0, -step_s),
            (step_m, step_s),
            (-step_m, -step_s),
        ] {
            let cm = (mu + dm).clamp(x_lo, x_hi);
            let cs = (sigma + ds).clamp(s_lo, s_hi);
            let (sse, ca, cb) = eval_sse(cm, cs);
            if sse + 1e-12 < best_sse {
                best_sse = sse;
                mu = cm;
                sigma = cs;
                amp = ca;
                best_bg = cb;
                improved = true;
            }
        }
        if !improved {
            step_m *= 0.55;
            step_s *= 0.55;
        }
    }

    let curve: Vec<f64> = centers
        .iter()
        .map(|&x| best_bg + amp * (-0.5 * ((x - mu) / sigma).powi(2)).exp())
        .collect();

    // Compute R^2 across the full histogram so both peak prominence and baseline return are captured
    let y_mean = total / (n as f64);
    let ss_tot: f64 = ys.iter().map(|&y| (y - y_mean).powi(2)).sum();
    let r2 = if ss_tot > 1e-9 {
        (1.0 - best_sse / ss_tot).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let fwhm_ns = FWHM_FACTOR * sigma;
    let fit = TofFit {
        mean_dt_ns: mu,
        sigma_ns: sigma,
        fwhm_ns,
        fwhm_ps: fwhm_ns * 1e3,
        lor_spatial_fwhm_mm: 0.5 * C_MM_PER_NS * fwhm_ns,
        amplitude: best_bg + amp,
        r_squared: r2,
    };
    (Some(fit), curve)
}

struct ChannelProps {
    light_yield_per_mev: f64,
    tau_decay_ns: f64,
    tau_rise_ns: f64,
    tts_sigma_ns: f64,
    eff_pde: f64,
    gain: f64,
    mu_511_per_cm: f64,
    pe_frac_511: f64,
}

fn load_channel_props(
    catalog: &Catalog,
    scint_id: &str,
    sensor_id: &str,
) -> Result<ChannelProps, String> {
    let scint = catalog.get(scint_id)?;
    let sensor = catalog.get(sensor_id)?;

    let light_yield_per_mev = scint
        .manifest
        .parameters
        .get("light_yield_ph_per_mev")
        .copied()
        .unwrap_or(10_000.0);
    let tau_decay_ns = scint
        .manifest
        .parameters
        .get("decay_time_ns")
        .copied()
        .unwrap_or(2.1);
    let mu_511_per_cm = scint
        .manifest
        .parameters
        .get("mu_511kev_per_cm")
        .copied()
        .unwrap_or(0.83);
    let pe_frac_511 = scint
        .manifest
        .parameters
        .get("photofraction_511kev")
        .copied()
        .unwrap_or(0.38);

    let response_curve = sensor
        .curves
        .get("pde_vs_wavelength")
        .or_else(|| sensor.curves.get("qe_vs_wavelength"));
    let eff_pde = match (scint.curves.get("emission_spectrum"), response_curve) {
        (Some(em), Some(resp)) => TabulatedCurve::spectral_weighted_average(em, resp),
        _ => sensor
            .manifest
            .parameters
            .get("peak_pde_or_qe")
            .copied()
            .unwrap_or(0.35),
    }
    .clamp(0.02, 0.95);

    let gain = sensor
        .manifest
        .parameters
        .get("gain")
        .copied()
        .unwrap_or(1.7e6);
    let tau_rise_ns = sensor
        .manifest
        .parameters
        .get("tau_rise_ns")
        .copied()
        .unwrap_or(1.5);
    let tts_sigma_ns = sensor
        .manifest
        .parameters
        .get("tts_sigma_ns")
        .copied()
        .unwrap_or_else(|| {
            // Typical Hamamatsu R9880U PMT TTS ~0.12 ns sigma; S14160 SiPM SPTR ~0.085 ns sigma
            if sensor_id.contains("r9880") {
                0.12
            } else {
                0.085
            }
        });

    Ok(ChannelProps {
        light_yield_per_mev,
        tau_decay_ns,
        tau_rise_ns,
        tts_sigma_ns,
        eff_pde,
        gain,
        mu_511_per_cm,
        pe_frac_511,
    })
}

/// Simulates single-channel pulse amplitude \[mV\], timestamp \[ns\], and whether the pulse clipped at `rail_mv`.
fn simulate_channel_hit(
    rng: &mut Rng,
    edep_kev: f64,
    t_true_ns: f64,
    props: &ChannelProps,
    cfg: &CoincConfig,
) -> Option<(f64, f64, bool)> {
    if edep_kev <= 0.0 || edep_kev < cfg.energy_min_kev {
        return None;
    }

    let mean_pe =
        (edep_kev * 1e-3) * props.light_yield_per_mev * cfg.light_collection_eff * props.eff_pde;
    let n_pe = rng.next_poisson(mean_pe.max(0.1));
    if n_pe == 0 {
        return None;
    }

    // Charge [C] -> peak current [A] -> TIA output voltage [mV] with electronic rail saturation
    let q_c = (n_pe as f64) * props.gain * 1.602_176_634e-19;
    let tau_eff_s = (props.tau_decay_ns + props.tau_rise_ns).max(1.0) * 1e-9;
    let v_peak_mv = (q_c / tau_eff_s) * cfg.rf_ohm * 1e3 * 0.65;
    let noise_mv = 0.25 + 0.0005 * cfg.rf_ohm;
    let v_raw_mv = (v_peak_mv + rng.next_normal(0.0, noise_mv)).max(0.0);
    let rail = if cfg.rail_mv > 50.0 {
        cfg.rail_mv
    } else {
        3300.0
    };
    let clipped = v_raw_mv >= rail * 0.98;
    let v_meas_mv = v_raw_mv.min(rail);

    if v_meas_mv < cfg.threshold_mv {
        return None;
    }

    // Multi-photoelectron scintillation timing statistics + sensor TTS/SPTR + electronic slew jitter
    let n_eff = (n_pe as f64).max(1.0);
    let sigma_scint_ns = (props.tau_decay_ns / n_eff.sqrt()) * 0.65;
    let sigma_tts_ns = props.tts_sigma_ns / (n_eff.min(25.0)).sqrt();
    let dv_dt_mv_per_ns = (v_meas_mv / props.tau_rise_ns.max(0.3)).max(1.0);
    let sigma_elec_ns = noise_mv / dv_dt_mv_per_ns;
    let sigma_opt_ns = cfg.optical_transit_sigma_ns / n_eff.sqrt();
    let sigma_tot_ns = (sigma_scint_ns.powi(2)
        + sigma_tts_ns.powi(2)
        + sigma_elec_ns.powi(2)
        + sigma_opt_ns.powi(2))
    .sqrt();

    // Leading-edge discriminator adds amplitude-dependent time walk; CFD cancels it
    let walk_ns = match cfg.discriminator {
        DiscriminatorKind::Cfd => 0.0,
        DiscriminatorKind::LeadingEdge => {
            let frac = (cfg.threshold_mv / v_meas_mv).clamp(0.0, 0.98);
            // Smooth rising-edge crossing time t_walk = -tau_rise * ln(1 - V_th/V_peak)
            -props.tau_rise_ns.max(0.4) * (1.0 - frac).ln()
        }
    };

    let t_meas = t_true_ns + walk_ns + rng.next_normal(0.0, sigma_tot_ns);
    Some((v_meas_mv, t_meas, clipped))
}

fn sample_gamma_edep_kev(rng: &mut Rng, thick_mm: f64, props: &ChannelProps) -> f64 {
    let p_int = 1.0 - (-props.mu_511_per_cm * (thick_mm / 10.0)).exp();
    if rng.next_f64() > p_int {
        return 0.0;
    }
    if rng.next_f64() < props.pe_frac_511 {
        511.0
    } else {
        // Compton continuum up to 340.7 keV edge
        let edge = 340.67;
        rng.next_f64().powf(0.75) * edge
    }
}

pub fn run_coincidence_sim(catalog: &Catalog, cfg: &CoincConfig) -> Result<CoincReport, String> {
    if cfg.events < 50 {
        return Err("Coincidence simulation requires at least 50 events".to_string());
    }
    if cfg.separation_mm <= 0.0 || cfg.det_x_mm <= 0.0 || cfg.det_y_mm <= 0.0 {
        return Err("Detector dimensions and separation_mm must be positive".to_string());
    }
    if cfg.coincidence_window_ns <= 0.0 {
        return Err("coincidence_window_ns must be > 0".to_string());
    }
    if !cfg.optical_transit_sigma_ns.is_finite() || cfg.optical_transit_sigma_ns < 0.0 {
        return Err(format!(
            "optical_transit_sigma_ns must be finite and >= 0, got {}",
            cfg.optical_transit_sigma_ns
        ));
    }

    let props = load_channel_props(catalog, &cfg.scintillator_id, &cfg.sensor_id)?;
    let mut rng = Rng::new(cfg.seed ^ 0xC01C_2026);

    let mut geometric_pairs = 0usize;
    let mut ch1_triggers = 0usize;
    let mut ch2_triggers = 0usize;
    let mut true_coincidences = 0usize;
    let mut accidental_coincidences = 0usize;
    let mut dts: Vec<f64> = Vec::with_capacity(cfg.events);
    let mut sum_v1 = 0.0;
    let mut sum_v2 = 0.0;
    let mut clipped_pulses = 0usize;
    let mut scatter_sample: Vec<[f64; 4]> = Vec::with_capacity(300);

    let tomo_target_thick = cfg.target_thick_mm.clamp(1.0, 400.0);
    let emb_size = [
        cfg.embedded_size_mm[0].clamp(5.0, cfg.det_x_mm.max(10.0)),
        cfg.embedded_size_mm[1].clamp(5.0, cfg.det_y_mm.max(10.0)),
        cfg.embedded_size_mm[2].clamp(5.0, 300.0),
    ];
    let emb_center = [
        cfg.embedded_center_mm[0].clamp(-0.45 * cfg.det_x_mm, 0.45 * cfg.det_x_mm),
        cfg.embedded_center_mm[1].clamp(-0.45 * cfg.det_y_mm, 0.45 * cfg.det_y_mm),
        cfg.embedded_center_mm[2].clamp(-150.0, 150.0),
    ];
    let emb_min_gap = if cfg.embedded_material.is_some() {
        2.0 * (emb_center[2].abs() + 0.5 * emb_size[2]) + 20.0
    } else {
        0.0
    };
    let tomo_gap = cfg
        .separation_mm
        .max(tomo_target_thick + 20.0)
        .max(emb_min_gap);
    let tomo_trk_sep = cfg.tracker_spacing_mm.clamp(30.0, 500.0);
    let tomo_p_mev = cfg.muon_momentum_mev_c.clamp(200.0, 50_000.0);
    let z_u2 = 0.5 * tomo_gap;
    let z_u1 = z_u2 + tomo_trk_sep;
    let z_l1 = -0.5 * tomo_gap;
    let z_l2 = z_l1 - tomo_trk_sep;
    let tomo_total_height = z_u1 - z_l2;
    let tomo_analytic_t0_mrad =
        highland_muon_theta0_mrad(cfg.target_material, tomo_target_thick, tomo_p_mev);
    let emb_analytic_t0_mrad = cfg
        .embedded_material
        .map(|m| highland_muon_theta0_mrad(m, emb_size[2], tomo_p_mev))
        .unwrap_or(0.0);
    let tomo_2d_bins: usize = 25;
    let tomo_2d_max_mrad =
        (3.5 * tomo_analytic_t0_mrad.max(emb_analytic_t0_mrad)).clamp(15.0, 120.0);
    let vox_nx = cfg.voxel_dims[0].clamp(6, 32);
    let vox_ny = cfg.voxel_dims[1].clamp(6, 32);
    let vox_nz = cfg.voxel_dims[2].clamp(6, 24);
    let vox_len = vox_nx * vox_ny * vox_nz;
    let vox_dx = cfg.det_x_mm / (vox_nx as f64);
    let vox_dy = cfg.det_y_mm / (vox_ny as f64);
    let vox_dz = (z_u2 - z_l1) / (vox_nz as f64);
    let mut vox_counts = vec![0u32; vox_len];
    let mut vox_theta2_sum = vec![0.0_f64; vox_len];
    let mut vox_path_cm = vec![0.0_f64; vox_len];
    let emb_bmin = [
        emb_center[0] - 0.5 * emb_size[0],
        emb_center[1] - 0.5 * emb_size[1],
        emb_center[2] - 0.5 * emb_size[2],
    ];
    let emb_bmax = [
        emb_center[0] + 0.5 * emb_size[0],
        emb_center[1] + 0.5 * emb_size[1],
        emb_center[2] + 0.5 * emb_size[2],
    ];
    let mut tomo_2d_counts = vec![0u32; tomo_2d_bins * tomo_2d_bins];
    let poca_bins: usize = 24;
    let poca_bw = (z_u2 - z_l1) / (poca_bins as f64);
    let poca_z_centers_mm: Vec<f64> = (0..poca_bins)
        .map(|i| z_l1 + (i as f64 + 0.5) * poca_bw)
        .collect();
    let mut poca_z_counts = vec![0u32; poca_bins];
    let mut poca_z_scattering_power = vec![0.0_f64; poca_bins];
    let mut tomo_tracks_reconstructed = 0usize;
    let mut tomo_sum_tx2 = 0.0_f64;
    let mut tomo_sum_ty2 = 0.0_f64;
    let mut tomo_sum_ts2 = 0.0_f64;
    let mut tomo_sample_tracks_xz: Vec<[f64; 9]> = Vec::with_capacity(48);

    let expected_dt_ns = match cfg.mode {
        CoincMode::MuonHodoscope => {
            // Downward relativistic muon (beta ~ 0.998) hits upper plane (Ch1) then lower (Ch2)
            cfg.separation_mm / (0.998 * C_MM_PER_NS)
        }
        CoincMode::Pet511 => {
            // Det 1 at -L/2, Det 2 at +L/2, source at +source_offset_mm -> dt = t2 - t1 = -2*z/c
            -2.0 * cfg.source_offset_mm / C_MM_PER_NS
        }
        CoincMode::MuonTomography => tomo_total_height / (0.998 * C_MM_PER_NS),
    };

    let n_planes = match cfg.mode {
        CoincMode::MuonHodoscope => cfg.n_planes.clamp(2, 3),
        CoincMode::Pet511 => 2,
        CoincMode::MuonTomography => 4,
    };

    for _ in 0..cfg.events {
        match cfg.mode {
            CoincMode::MuonHodoscope => {
                let cos_th = sample_cosmic_cos_theta(&mut rng);
                let sin_th = (1.0 - cos_th * cos_th).max(0.0).sqrt();
                let phi = rng.next_f64() * TAU;

                let x1 = (rng.next_f64() - 0.5) * cfg.det_x_mm;
                let y1 = (rng.next_f64() - 0.5) * cfg.det_y_mm;
                let dx = (cfg.separation_mm * sin_th / cos_th) * phi.cos();
                let dy = (cfg.separation_mm * sin_th / cos_th) * phi.sin();
                let x2 = x1 + dx;
                let y2 = y1 + dy;

                let hits_plane2 = x2.abs() <= 0.5 * cfg.det_x_mm && y2.abs() <= 0.5 * cfg.det_y_mm;

                // MIP deposition (~2.0 MeV/cm in plastic scintillator) with Gamma/Landau-like straggling
                let path_cm = (cfg.det_thick_mm / 10.0) / cos_th;
                let mean_mip_kev = 2000.0 * path_cm;
                let edep1 = rng.next_gamma(6.0, mean_mip_kev / 6.0);
                let hit1 = simulate_channel_hit(&mut rng, edep1, 0.0, &props, cfg);
                if let Some((_, _, c1)) = hit1 {
                    ch1_triggers += 1;
                    if c1 {
                        clipped_pulses += 1;
                    }
                }

                if hits_plane2 {
                    geometric_pairs += 1;
                    let flight_mm = cfg.separation_mm / cos_th;
                    let t2_true = flight_mm / (0.998 * C_MM_PER_NS);
                    let edep2 = rng.next_gamma(6.0, mean_mip_kev / 6.0);
                    let hit2 = simulate_channel_hit(&mut rng, edep2, t2_true, &props, cfg);
                    if let Some((_, _, c2)) = hit2 {
                        ch2_triggers += 1;
                        if c2 {
                            clipped_pulses += 1;
                        }
                    }
                    let mid_ok = if n_planes >= 3 {
                        let edep_mid = rng.next_gamma(6.0, mean_mip_kev / 6.0);
                        simulate_channel_hit(&mut rng, edep_mid, 0.5 * t2_true, &props, cfg)
                            .is_some()
                    } else {
                        true
                    };
                    if mid_ok {
                        if let (Some((v1, t1, _)), Some((v2, t2, _))) = (hit1, hit2) {
                            let dt = t2 - t1;
                            if dt.abs() <= cfg.coincidence_window_ns {
                                true_coincidences += 1;
                                dts.push(dt);
                                sum_v1 += v1;
                                sum_v2 += v2;
                                if scatter_sample.len() < 260 {
                                    scatter_sample.push([v1, v2, dt, 0.0]);
                                }
                            }
                        }
                    }
                }
            }
            CoincMode::Pet511 => {
                // Back-to-back 511 keV pair emitted along LOR with small angular spread
                geometric_pairs += 1;
                let d1 = (0.5 * cfg.separation_mm + cfg.source_offset_mm).max(1.0);
                let d2 = (0.5 * cfg.separation_mm - cfg.source_offset_mm).max(1.0);
                // Depth-of-interaction (DOI) exponential sampling inside both crystals
                let mu_per_mm = props.mu_511_per_cm / 10.0;
                let doi1 = (-rng.next_f64().max(1e-9).ln() / mu_per_mm).min(cfg.det_thick_mm);
                let doi2 = (-rng.next_f64().max(1e-9).ln() / mu_per_mm).min(cfg.det_thick_mm);
                let t1_true = (d1 + doi1) / C_MM_PER_NS;
                let t2_true = (d2 + doi2) / C_MM_PER_NS;

                let edep1 = sample_gamma_edep_kev(&mut rng, cfg.det_thick_mm, &props);
                let edep2 = sample_gamma_edep_kev(&mut rng, cfg.det_thick_mm, &props);

                let hit1 = simulate_channel_hit(&mut rng, edep1, t1_true, &props, cfg);
                let hit2 = simulate_channel_hit(&mut rng, edep2, t2_true, &props, cfg);
                if let Some((_, _, c1)) = hit1 {
                    ch1_triggers += 1;
                    if c1 {
                        clipped_pulses += 1;
                    }
                }
                if let Some((_, _, c2)) = hit2 {
                    ch2_triggers += 1;
                    if c2 {
                        clipped_pulses += 1;
                    }
                }
                if let (Some((v1, t1, _)), Some((v2, t2, _))) = (hit1, hit2) {
                    let dt = t2 - t1;
                    if dt.abs() <= cfg.coincidence_window_ns {
                        true_coincidences += 1;
                        dts.push(dt);
                        sum_v1 += v1;
                        sum_v2 += v2;
                        if scatter_sample.len() < 260 {
                            scatter_sample.push([v1, v2, dt, 0.0]);
                        }
                    }
                }
            }
            CoincMode::MuonTomography => {
                // 4-plane cosmic muon scattering tomography (U1, U2 above target; L1, L2 below target)
                let cos_th = sample_cosmic_cos_theta(&mut rng);
                let sin_th = (1.0 - cos_th * cos_th).max(0.0).sqrt();
                let phi = rng.next_f64() * TAU;

                let u_in = [sin_th * phi.cos(), sin_th * phi.sin(), -cos_th];
                let x_u1 = (rng.next_f64() - 0.5) * cfg.det_x_mm;
                let y_u1 = (rng.next_f64() - 0.5) * cfg.det_y_mm;

                let s_u2 = (z_u2 - z_u1) / u_in[2];
                let x_u2 = x_u1 + s_u2 * u_in[0];
                let y_u2 = y_u1 + s_u2 * u_in[1];
                let hits_u2 = x_u2.abs() <= 0.5 * cfg.det_x_mm && y_u2.abs() <= 0.5 * cfg.det_y_mm;

                let path_cm = (cfg.det_thick_mm / 10.0) / cos_th;
                let mean_mip_kev = 2000.0 * path_cm;
                let edep_u1 = rng.next_gamma(6.0, mean_mip_kev / 6.0);
                let hit1 = simulate_channel_hit(&mut rng, edep_u1, 0.0, &props, cfg);
                if let Some((_, _, c1)) = hit1 {
                    ch1_triggers += 1;
                    if c1 {
                        clipped_pulses += 1;
                    }
                }

                if hits_u2 {
                    let p_u1 = [x_u1, y_u1, z_u1];
                    let bg_bmin = [
                        -0.5 * cfg.det_x_mm,
                        -0.5 * cfg.det_y_mm,
                        -0.5 * tomo_target_thick,
                    ];
                    let bg_bmax = [
                        0.5 * cfg.det_x_mm,
                        0.5 * cfg.det_y_mm,
                        0.5 * tomo_target_thick,
                    ];
                    let seg_bg = ray_aabb_segment(p_u1, u_in, bg_bmin, bg_bmax);
                    let seg_obj = cfg
                        .embedded_material
                        .and_then(|_| ray_aabb_segment(p_u1, u_in, emb_bmin, emb_bmax));

                    let (s_mid, eff_x_over_x0, eff_thick_mm) =
                        match (seg_bg, seg_obj, cfg.embedded_material) {
                            (Some((b0, b1)), Some((o0, o1)), Some(obj_mat)) => {
                                let l_obj = (o1 - o0).max(0.0);
                                let overlap = (b1.min(o1) - b0.max(o0)).max(0.0);
                                let l_bg = ((b1 - b0) - overlap).max(0.0);
                                let w_bg = l_bg / cfg.target_material.radiation_length_mm();
                                let w_obj = l_obj / obj_mat.radiation_length_mm();
                                let w_tot = (w_bg + w_obj).max(1e-12);
                                let s_w =
                                    (w_bg * 0.5 * (b0 + b1) + w_obj * 0.5 * (o0 + o1)) / w_tot;
                                let eff_len = if w_obj >= w_bg { l_obj } else { l_bg + l_obj };
                                (s_w, w_bg + w_obj, eff_len)
                            }
                            (None, Some((o0, o1)), Some(obj_mat)) => {
                                let l_obj = (o1 - o0).max(0.0);
                                (
                                    0.5 * (o0 + o1),
                                    l_obj / obj_mat.radiation_length_mm(),
                                    l_obj,
                                )
                            }
                            (Some((b0, b1)), _, _) => {
                                let l_bg = (b1 - b0).max(0.0);
                                (
                                    0.5 * (b0 + b1),
                                    l_bg / cfg.target_material.radiation_length_mm(),
                                    l_bg,
                                )
                            }
                            _ => {
                                let s0 = (0.0 - z_u1) / u_in[2];
                                let path_slab = tomo_target_thick / cos_th;
                                (
                                    s0,
                                    path_slab / cfg.target_material.radiation_length_mm(),
                                    path_slab,
                                )
                            }
                        };
                    let x_t = x_u1 + s_mid * u_in[0];
                    let y_t = y_u1 + s_mid * u_in[1];
                    let z_t = z_u1 + s_mid * u_in[2];

                    // PDG Highland multiple Coulomb scattering across combined matrix + embedded object
                    let theta0_rad = highland_theta0_from_rad_thickness(
                        eff_x_over_x0,
                        tomo_p_mev,
                        MUON_MASS_MEV,
                        1.0,
                    );
                    let (dtx_rad, dx_off) = sample_planar_mcs(&mut rng, theta0_rad, eff_thick_mm);
                    let (dty_rad, dy_off) = sample_planar_mcs(&mut rng, theta0_rad, eff_thick_mm);

                    // Orthonormal basis (e1, e2) perpendicular to u_in
                    let e1_raw = [u_in[2], 0.0, -u_in[0]];
                    let e1_norm = (e1_raw[0] * e1_raw[0] + e1_raw[2] * e1_raw[2])
                        .sqrt()
                        .max(1e-12);
                    let e1 = [e1_raw[0] / e1_norm, 0.0, e1_raw[2] / e1_norm];
                    let e2 = [
                        u_in[1] * e1[2] - u_in[2] * e1[1],
                        u_in[2] * e1[0] - u_in[0] * e1[2],
                        u_in[0] * e1[1] - u_in[1] * e1[0],
                    ];
                    let tx_tan = dtx_rad.clamp(-1.1, 1.1).tan();
                    let ty_tan = dty_rad.clamp(-1.1, 1.1).tan();
                    let u_out_raw = [
                        u_in[0] + tx_tan * e1[0] + ty_tan * e2[0],
                        u_in[1] + tx_tan * e1[1] + ty_tan * e2[1],
                        u_in[2] + tx_tan * e1[2] + ty_tan * e2[2],
                    ];
                    let u_out_n = (u_out_raw[0] * u_out_raw[0]
                        + u_out_raw[1] * u_out_raw[1]
                        + u_out_raw[2] * u_out_raw[2])
                        .sqrt()
                        .max(1e-12);
                    let u_out = [
                        u_out_raw[0] / u_out_n,
                        u_out_raw[1] / u_out_n,
                        u_out_raw[2] / u_out_n,
                    ];
                    if u_out[2] < -1e-3 {
                        // Subtract correlated 0.5 * L * dtheta already produced by pivoting at midpoint z_t
                        // so exit-face displacement matches PDG Eq. 34.18-34.19 with zero PoCA Z bias.
                        let dx_mid = dx_off - 0.5 * eff_thick_mm * dtx_rad;
                        let dy_mid = dy_off - 0.5 * eff_thick_mm * dty_rad;
                        let p_exit = [
                            x_t + dx_mid * e1[0] + dy_mid * e2[0],
                            y_t + dx_mid * e1[1] + dy_mid * e2[1],
                            z_t,
                        ];
                        let s_l1 = (z_l1 - p_exit[2]) / u_out[2];
                        let x_l1 = p_exit[0] + s_l1 * u_out[0];
                        let y_l1 = p_exit[1] + s_l1 * u_out[1];
                        let s_l2 = (z_l2 - p_exit[2]) / u_out[2];
                        let x_l2 = p_exit[0] + s_l2 * u_out[0];
                        let y_l2 = p_exit[1] + s_l2 * u_out[1];

                        let hits_l1 =
                            x_l1.abs() <= 0.5 * cfg.det_x_mm && y_l1.abs() <= 0.5 * cfg.det_y_mm;
                        let hits_l2 =
                            x_l2.abs() <= 0.5 * cfg.det_x_mm && y_l2.abs() <= 0.5 * cfg.det_y_mm;

                        if hits_l1 && hits_l2 {
                            geometric_pairs += 1;
                            let path_total = s_mid + s_l2;
                            let t2_true = path_total / (0.998 * C_MM_PER_NS);
                            let edep_l2 = rng.next_gamma(6.0, mean_mip_kev / 6.0);
                            let hit2 =
                                simulate_channel_hit(&mut rng, edep_l2, t2_true, &props, cfg);
                            if let Some((_, _, c2)) = hit2 {
                                ch2_triggers += 1;
                                if c2 {
                                    clipped_pulses += 1;
                                }
                            }
                            if let (Some((v1, t1, _)), Some((v2, t2, _))) = (hit1, hit2) {
                                let dt = t2 - t1;
                                if dt.abs() <= cfg.coincidence_window_ns {
                                    true_coincidences += 1;
                                    dts.push(dt);
                                    sum_v1 += v1;
                                    sum_v2 += v2;
                                    if scatter_sample.len() < 260 {
                                        scatter_sample.push([v1, v2, dt, 0.0]);
                                    }

                                    let dtx_mrad = dtx_rad * 1e3;
                                    let dty_mrad = dty_rad * 1e3;
                                    let dot_u = (u_in[0] * u_out[0]
                                        + u_in[1] * u_out[1]
                                        + u_in[2] * u_out[2])
                                        .clamp(-1.0, 1.0);
                                    let theta_space_mrad = dot_u.acos() * 1e3;

                                    tomo_tracks_reconstructed += 1;
                                    tomo_sum_tx2 += dtx_mrad * dtx_mrad;
                                    tomo_sum_ty2 += dty_mrad * dty_mrad;
                                    tomo_sum_ts2 += theta_space_mrad * theta_space_mrad;

                                    if dtx_mrad.abs() <= tomo_2d_max_mrad
                                        && dty_mrad.abs() <= tomo_2d_max_mrad
                                    {
                                        let bx = (((dtx_mrad + tomo_2d_max_mrad)
                                            / (2.0 * tomo_2d_max_mrad))
                                            * (tomo_2d_bins as f64))
                                            as usize;
                                        let by = (((dty_mrad + tomo_2d_max_mrad)
                                            / (2.0 * tomo_2d_max_mrad))
                                            * (tomo_2d_bins as f64))
                                            as usize;
                                        let idx2d = by.min(tomo_2d_bins - 1) * tomo_2d_bins
                                            + bx.min(tomo_2d_bins - 1);
                                        tomo_2d_counts[idx2d] += 1;
                                    }

                                    let vox_dims_arr = [vox_nx, vox_ny, vox_nz];
                                    let vox_mins_arr =
                                        [-0.5 * cfg.det_x_mm, -0.5 * cfg.det_y_mm, z_l1];
                                    let vox_sizes_arr = [vox_dx, vox_dy, vox_dz];
                                    let p_u2 = [x_u2, y_u2, z_u2];
                                    let p_l1 = [x_l1, y_l1, z_l1];
                                    if let Some(poca) = compute_poca_3d(p_u2, u_in, p_l1, u_out) {
                                        if poca[2] >= z_l1 && poca[2] <= z_u2 {
                                            accumulate_voxel_path_cm(
                                                p_u2,
                                                poca,
                                                vox_dims_arr,
                                                vox_mins_arr,
                                                vox_sizes_arr,
                                                &mut vox_path_cm,
                                            );
                                            accumulate_voxel_path_cm(
                                                poca,
                                                p_l1,
                                                vox_dims_arr,
                                                vox_mins_arr,
                                                vox_sizes_arr,
                                                &mut vox_path_cm,
                                            );
                                            let bz = (((poca[2] - z_l1) / poca_bw) as usize)
                                                .min(poca_bins - 1);
                                            poca_z_counts[bz] += 1;
                                            poca_z_scattering_power[bz] +=
                                                theta_space_mrad * theta_space_mrad;
                                            let half_x = 0.5 * cfg.det_x_mm;
                                            let half_y = 0.5 * cfg.det_y_mm;
                                            if poca[0] >= -half_x
                                                && poca[0] <= half_x
                                                && poca[1] >= -half_y
                                                && poca[1] <= half_y
                                            {
                                                let vx = (((poca[0] + half_x) / vox_dx) as usize)
                                                    .min(vox_nx - 1);
                                                let vy = (((poca[1] + half_y) / vox_dy) as usize)
                                                    .min(vox_ny - 1);
                                                let vz = (((poca[2] - z_l1) / vox_dz) as usize)
                                                    .min(vox_nz - 1);
                                                let vidx = (vz * vox_ny + vy) * vox_nx + vx;
                                                vox_counts[vidx] += 1;
                                                vox_theta2_sum[vidx] +=
                                                    theta_space_mrad * theta_space_mrad;
                                            }
                                        } else {
                                            accumulate_voxel_path_cm(
                                                p_u2,
                                                p_l1,
                                                vox_dims_arr,
                                                vox_mins_arr,
                                                vox_sizes_arr,
                                                &mut vox_path_cm,
                                            );
                                        }
                                    } else {
                                        accumulate_voxel_path_cm(
                                            p_u2,
                                            p_l1,
                                            vox_dims_arr,
                                            vox_mins_arr,
                                            vox_sizes_arr,
                                            &mut vox_path_cm,
                                        );
                                    }

                                    if tomo_sample_tracks_xz.len() < 48 {
                                        tomo_sample_tracks_xz.push([
                                            x_u1,
                                            z_u1,
                                            x_u2,
                                            z_u2,
                                            x_l1,
                                            z_l1,
                                            x_l2,
                                            z_l2,
                                            theta_space_mrad,
                                        ]);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let n_true_f = true_coincidences.max(1) as f64;
    let geometric_acceptance_pct = (geometric_pairs as f64) / (cfg.events as f64) * 100.0;
    let coincidence_efficiency_pct = (true_coincidences as f64) / (cfg.events as f64) * 100.0;

    // Multi-detector solid angle, physical R_true, singles R1/R2, R_acc = 2*tau*R1*R2, and NECR
    let area_cm2 = (cfg.det_x_mm * cfg.det_y_mm) / 100.0;
    let eps1 = (ch1_triggers as f64) / (cfg.events as f64);
    let eps2 = if matches!(
        cfg.mode,
        CoincMode::MuonHodoscope | CoincMode::MuonTomography
    ) {
        (ch2_triggers as f64) / (geometric_pairs.max(1) as f64)
    } else {
        (ch2_triggers as f64) / (cfg.events as f64)
    };
    let eps_coinc_given_geo = (true_coincidences as f64) / (geometric_pairs.max(1) as f64);

    let (omega1, omega2, omega_coinc, geom_factor_cm2_sr, r1_hz, r2_hz, r_true_hz) = match cfg.mode
    {
        CoincMode::MuonHodoscope | CoincMode::MuonTomography => {
            let eff_sep = if cfg.mode == CoincMode::MuonTomography {
                tomo_total_height
            } else {
                cfg.separation_mm
            };
            // Solid angle of lower paddle viewed from center of upper paddle
            let om = rect_solid_angle_sr(cfg.det_x_mm, cfg.det_y_mm, eff_sep);
            // MC-integrated effective acceptance: G = A * (pi/2) * acceptance_frac, the tracks being
            // sampled as dN ∝ cos³θ dΩ over the upper paddle
            // (int_0^{pi/2} cos^2(theta) cos(theta) * 2*pi*sin(theta) dtheta = pi/2)
            let g_mc = area_cm2 * (PI / 2.0) * (geometric_acceptance_pct / 100.0);
            let flux_per_s = cfg.muon_flux_cm2_min_sr.max(0.0) / 60.0;
            // Muon rate through a single horizontal paddle = (pi/2)*I0*A (benchmark l2)
            let r_muon_single = flux_per_s * area_cm2 * (PI / 2.0);
            let r1 = cfg.background_rate_hz.max(0.0) + r_muon_single * eps1;
            let r2 = cfg.background_rate_hz.max(0.0) + r_muon_single * eps2;
            let r_true = flux_per_s * g_mc * eps_coinc_given_geo;
            (om, om, om, g_mc, r1, r2, r_true)
        }
        CoincMode::Pet511 => {
            let d1 = (0.5 * cfg.separation_mm + cfg.source_offset_mm).max(1.0);
            let d2 = (0.5 * cfg.separation_mm - cfg.source_offset_mm).max(1.0);
            let om1 = rect_solid_angle_sr(cfg.det_x_mm, cfg.det_y_mm, d1);
            let om2 = rect_solid_angle_sr(cfg.det_x_mm, cfg.det_y_mm, d2);
            let om_c = om1.min(om2);
            let act = cfg.source_activity_bq.max(0.0);
            // Each annihilation emits two 511 keV photons; single-detector coverage is Omega/(4*pi)
            let r1 = cfg.background_rate_hz.max(0.0) + 2.0 * act * (om1 / (4.0 * PI)) * eps1;
            let r2 = cfg.background_rate_hz.max(0.0) + 2.0 * act * (om2 / (4.0 * PI)) * eps2;
            // Back-to-back pair acceptance over opposing hemispheres is Omega_coinc / (2*pi)
            let r_true = act * (om_c / (2.0 * PI)) * eps_coinc_given_geo;
            (om1, om2, om_c, area_cm2 * om_c, r1, r2, r_true)
        }
    };

    let r_acc_hz = if n_planes >= 3 {
        analytic_triple_random_hz(cfg.coincidence_window_ns, r1_hz, r2_hz, r2_hz)
    } else {
        analytic_random_coincidence_hz(cfg.coincidence_window_ns, r1_hz, r2_hz)
    };

    // Inject accidental coincidences uniformly across [-window, +window]. The MC true coincidences
    // stand for a live time T = n_true / R_true, so the accidental count is Poisson(R_acc * T)
    // with the full singles rates (benchmark m4).
    let analytic_rand_hz = analytic_random_coincidence_hz(
        cfg.coincidence_window_ns,
        cfg.background_rate_hz,
        cfg.background_rate_hz,
    );
    let live_time_equiv_s = if r_true_hz > 1e-12 {
        true_coincidences as f64 / r_true_hz
    } else {
        0.0
    };
    let n_rand = rng.next_poisson(r_acc_hz * live_time_equiv_s) as usize;
    for _ in 0..n_rand {
        let dt_rand = (2.0 * rng.next_f64() - 1.0) * cfg.coincidence_window_ns;
        dts.push(dt_rand);
        accidental_coincidences += 1;
        if scatter_sample.len() < 300 {
            let v1 = (cfg.threshold_mv * (1.0 + rng.next_f64() * 2.0)).min(cfg.rail_mv.max(50.0));
            let v2 = (cfg.threshold_mv * (1.0 + rng.next_f64() * 2.0)).min(cfg.rail_mv.max(50.0));
            scatter_sample.push([v1, v2, dt_rand, 1.0]);
        }
    }

    // Build TOF histogram tightly focused around the signal peak (or full window if wide)
    let n_bins = cfg.tof_bins.clamp(20, 120);
    let (h_min, h_max) = if dts.len() >= 10 {
        let mut sorted = dts.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let p02 = sorted[(sorted.len() as f64 * 0.02) as usize];
        let p98 = sorted[((sorted.len() as f64 * 0.98) as usize).min(sorted.len() - 1)];
        let span = (p98 - p02).max(0.4);
        let pad = 0.25 * span;
        (
            (p02 - pad).max(-cfg.coincidence_window_ns),
            (p98 + pad).min(cfg.coincidence_window_ns),
        )
    } else {
        (-cfg.coincidence_window_ns, cfg.coincidence_window_ns)
    };
    let bw = ((h_max - h_min) / (n_bins as f64)).max(1e-4);
    let tof_bin_centers_ns: Vec<f64> = (0..n_bins).map(|i| h_min + (i as f64 + 0.5) * bw).collect();
    let mut tof_counts = vec![0u32; n_bins];
    for &dt in &dts {
        if dt >= h_min && dt <= h_max {
            let idx = (((dt - h_min) / bw) as usize).min(n_bins - 1);
            tof_counts[idx] += 1;
        }
    }

    let (tof_fit, tof_fit_curve) = fit_tof_histogram(&tof_bin_centers_ns, &tof_counts);
    let true_to_random_ratio = if r_acc_hz > 1e-12 {
        r_true_hz / r_acc_hz
    } else {
        f64::INFINITY.min(999_999.0)
    };
    let necr_hz = if r_true_hz + 2.0 * r_acc_hz > 1e-12 {
        (r_true_hz * r_true_hz) / (r_true_hz + 2.0 * r_acc_hz)
    } else {
        0.0
    };

    let geometry = CoincGeometryMetrics {
        n_planes,
        det_x_mm: cfg.det_x_mm,
        det_y_mm: cfg.det_y_mm,
        det_thick_mm: cfg.det_thick_mm,
        separation_mm: cfg.separation_mm,
        source_offset_mm: cfg.source_offset_mm,
        solid_angle_det1_sr: omega1,
        solid_angle_det2_sr: omega2,
        solid_angle_coinc_sr: omega_coinc,
        solid_angle_fraction_pct: (omega_coinc / (2.0 * PI)) * 100.0,
        geometric_factor_cm2_sr: geom_factor_cm2_sr,
        r1_singles_hz: r1_hz,
        r2_singles_hz: r2_hz,
        r_true_hz,
        r_acc_hz,
        true_to_random_ratio: if true_to_random_ratio.is_finite() {
            true_to_random_ratio
        } else {
            999_999.0
        },
        necr_hz,
    };

    // Benchtop hardware trigger & coincidence chain model:
    // Fast Comparator -> Pulse Stretcher (tau_stretch) -> Hardware AND Gate -> STM32 Timer Capture
    let comp_delay_ns = cfg.comparator_prop_delay_ns.max(0.0);
    let stretch_ns = cfg.pulse_stretch_ns.max(1.0);
    let min_ov_ns = cfg.min_and_overlap_ns.clamp(0.1, stretch_ns * 0.9);
    let eff_hw_win_ns = (stretch_ns - min_ov_ns).max(0.5);
    let mcu_lat_us = cfg.mcu_capture_latency_us.max(0.0);
    let mut and_gate_events = 0usize;
    let mut sum_overlap_ns = 0.0_f64;
    for &dt in &dts {
        let ov = stretch_ns - dt.abs();
        if ov >= min_ov_ns {
            and_gate_events += 1;
            sum_overlap_ns += ov;
        }
    }
    let mean_and_overlap_ns = if and_gate_events > 0 {
        sum_overlap_ns / (and_gate_events as f64)
    } else {
        0.0
    };
    let and_pass_frac = if dts.is_empty() {
        1.0
    } else {
        (and_gate_events as f64) / (dts.len() as f64)
    };
    let hw_rand_hz = if n_planes >= 3 {
        analytic_triple_random_hz(eff_hw_win_ns, r1_hz, r2_hz, r2_hz)
    } else {
        analytic_random_coincidence_hz(eff_hw_win_ns, r1_hz, r2_hz)
    };
    let and_gate_rate_hz = r_true_hz * and_pass_frac + hw_rand_hz;
    let tau_mcu_s = mcu_lat_us * 1e-6;
    let mcu_captured_rate_hz = and_gate_rate_hz / (1.0 + and_gate_rate_hz * tau_mcu_s);
    let mcu_dead_time_loss_pct = if and_gate_rate_hz > 1e-12 {
        100.0 * (1.0 - mcu_captured_rate_hz / and_gate_rate_hz)
    } else {
        0.0
    };
    let mcu_captured_events =
        ((and_gate_events as f64) / (1.0 + and_gate_rate_hz * tau_mcu_s)).round() as usize;
    let mcu_dropped_events = and_gate_events.saturating_sub(mcu_captured_events);
    let hardware_readout = Some(HardwareReadoutReport {
        comparator_prop_delay_ns: comp_delay_ns,
        pulse_stretch_ns: stretch_ns,
        min_and_overlap_ns: min_ov_ns,
        effective_resolving_window_ns: eff_hw_win_ns,
        mcu_capture_latency_us: mcu_lat_us,
        mean_and_overlap_ns,
        and_gate_rate_hz,
        mcu_captured_rate_hz,
        mcu_dead_time_loss_pct,
        and_gate_events,
        mcu_captured_events,
        mcu_dropped_events,
    });

    let tomography = if cfg.mode == CoincMode::MuonTomography {
        let n_rec = tomo_tracks_reconstructed.max(1) as f64;
        let rms_x = (tomo_sum_tx2 / n_rec).sqrt();
        let rms_y = (tomo_sum_ty2 / n_rec).sqrt();
        let rms_space = (tomo_sum_ts2 / n_rec).sqrt();
        let total_poca_pwr: f64 = poca_z_scattering_power.iter().sum();
        let reconstructed_target_z_mm = if total_poca_pwr > 0.0 {
            let peak_bin = poca_z_scattering_power
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(i, _)| i)
                .unwrap_or(poca_bins / 2);
            let lo = peak_bin.saturating_sub(2);
            let hi = (peak_bin + 2).min(poca_bins - 1);
            let mut wz = 0.0;
            let mut wsum = 0.0;
            for i in lo..=hi {
                wz += poca_z_centers_mm[i] * poca_z_scattering_power[i];
                wsum += poca_z_scattering_power[i];
            }
            if wsum > 0.0 {
                Some(wz / wsum)
            } else {
                None
            }
        } else {
            None
        };
        let loss = tomography::estimated_muon_momentum_loss_fraction(
            cfg.target_material,
            tomo_target_thick,
            tomo_p_mev,
        );
        let mut tomo_warnings = Vec::new();
        if loss > tomography::MOMENTUM_LOSS_WARN_FRACTION {
            tomo_warnings.push(format!(
                "Estimated muon momentum loss in the target {:.0} % (> {:.0} %): the Highland theta_0 uses the entry momentum and underestimates the scattering (benchmark n).",
                100.0 * loss,
                100.0 * tomography::MOMENTUM_LOSS_WARN_FRACTION
            ));
        }
        Some(TomographyReport {
            target_material: cfg.target_material,
            target_atomic_z: cfg.target_material.atomic_z(),
            target_density_g_cm3: cfg.target_material.density_g_cm3(),
            target_radiation_length_mm: cfg.target_material.radiation_length_mm(),
            target_thick_mm: tomo_target_thick,
            target_z_center_mm: 0.0,
            x_over_x0: tomo_target_thick / cfg.target_material.radiation_length_mm(),
            muon_momentum_mev_c: tomo_p_mev,
            plane_z_positions_mm: [z_u1, z_u2, z_l1, z_l2],
            analytic_highland_theta0_mrad: tomo_analytic_t0_mrad,
            measured_rms_theta_x_mrad: rms_x,
            measured_rms_theta_y_mrad: rms_y,
            measured_rms_theta_space_mrad: rms_space,
            tracks_reconstructed: tomo_tracks_reconstructed,
            angle_2d_bins: tomo_2d_bins,
            angle_2d_max_mrad: tomo_2d_max_mrad,
            angle_2d_counts: tomo_2d_counts,
            rms_vs_z_curve: build_rms_vs_z_curve(tomo_target_thick, tomo_p_mev),
            poca_z_centers_mm,
            poca_z_counts,
            poca_z_scattering_power,
            reconstructed_target_z_mm,
            sample_tracks_xz: tomo_sample_tracks_xz,
            estimated_momentum_loss_pct: 100.0 * loss,
            warnings: tomo_warnings,
            voxel_poca: Some({
                let dz_cm = (vox_dz / 10.0).max(1e-3);
                let mut lambda_vec = vec![0.0_f32; vox_len];
                let mut voxels_populated = 0usize;
                let mut max_lambda = 0.0_f64;
                let mut peak_voxel_center_mm: Option<[f64; 3]> = None;
                let mut obj_vals: Vec<f64> = Vec::new();
                let mut bg_vals: Vec<f64> = Vec::new();
                let x_min = -0.5 * cfg.det_x_mm;
                let y_min = -0.5 * cfg.det_y_mm;
                let has_emb = cfg.embedded_material.is_some();

                let min_path_cm = 1.0 * dz_cm;
                // Path-length-weighted 3x3x3 Gaussian MLE (sigma = 1 voxel) on
                // scattering density lambda = sum(K * theta^2) / sum(K * path_cm)
                // to suppress single-voxel tail-scattering spikes while preserving
                // exact local scattering density scale (Schultz et al. / Thomay et al.).
                let mut reg_theta2 = vec![0.0_f64; vox_len];
                let mut reg_path = vec![0.0_f64; vox_len];
                for iz in 0..vox_nz {
                    for iy in 0..vox_ny {
                        for ix in 0..vox_nx {
                            let idx = (iz * vox_ny + iy) * vox_nx + ix;
                            if vox_path_cm[idx] <= 1e-6 {
                                continue;
                            }
                            let mut num = 0.0_f64;
                            let mut den = 0.0_f64;
                            for dz in -1_i64..=1 {
                                let zz = iz as i64 + dz;
                                if zz < 0 || zz >= vox_nz as i64 {
                                    continue;
                                }
                                for dy in -1_i64..=1 {
                                    let yy = iy as i64 + dy;
                                    if yy < 0 || yy >= vox_ny as i64 {
                                        continue;
                                    }
                                    for dx in -1_i64..=1 {
                                        let xx = ix as i64 + dx;
                                        if xx < 0 || xx >= vox_nx as i64 {
                                            continue;
                                        }
                                        let j = (zz as usize * vox_ny + yy as usize) * vox_nx
                                            + xx as usize;
                                        let pj = vox_path_cm[j];
                                        if pj <= 1e-6 {
                                            continue;
                                        }
                                        let r2 = (dx * dx + dy * dy + dz * dz) as f64;
                                        let w = (-0.5 * r2).exp();
                                        num += w * vox_theta2_sum[j];
                                        den += w * pj;
                                    }
                                }
                            }
                            reg_theta2[idx] = num;
                            reg_path[idx] = den;
                        }
                    }
                }
                for iz in 0..vox_nz {
                    let cz = z_l1 + (iz as f64 + 0.5) * vox_dz;
                    for iy in 0..vox_ny {
                        let cy = y_min + (iy as f64 + 0.5) * vox_dy;
                        for ix in 0..vox_nx {
                            let cx = x_min + (ix as f64 + 0.5) * vox_dx;
                            let idx = (iz * vox_ny + iy) * vox_nx + ix;
                            let path_cm = vox_path_cm[idx];
                            let cnt = vox_counts[idx];
                            if path_cm > 1e-6 && reg_path[idx] > 1e-6 {
                                if cnt > 0 {
                                    voxels_populated += 1;
                                }
                                let lam = reg_theta2[idx] / reg_path[idx];
                                lambda_vec[idx] = lam as f32;
                                if path_cm >= 2.0 * dz_cm && cnt >= 2 && lam > max_lambda {
                                    max_lambda = lam;
                                    peak_voxel_center_mm = Some([cx, cy, cz]);
                                }
                                if path_cm >= min_path_cm {
                                    let in_roi = if has_emb {
                                        cx >= emb_bmin[0]
                                            && cx <= emb_bmax[0]
                                            && cy >= emb_bmin[1]
                                            && cy <= emb_bmax[1]
                                            && cz >= emb_bmin[2]
                                            && cz <= emb_bmax[2]
                                    } else {
                                        cz.abs() <= 0.5 * tomo_target_thick
                                    };
                                    if in_roi {
                                        obj_vals.push(lam);
                                    } else {
                                        bg_vals.push(lam);
                                    }
                                }
                            }
                        }
                    }
                }
                if peak_voxel_center_mm.is_none() {
                    if let Some((idx, &val)) = lambda_vec
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                    {
                        if val > 0.0 {
                            max_lambda = val as f64;
                            let iz = idx / (vox_nx * vox_ny);
                            let rem = idx % (vox_nx * vox_ny);
                            let iy = rem / vox_nx;
                            let ix = rem % vox_nx;
                            peak_voxel_center_mm = Some([
                                x_min + (ix as f64 + 0.5) * vox_dx,
                                y_min + (iy as f64 + 0.5) * vox_dy,
                                z_l1 + (iz as f64 + 0.5) * vox_dz,
                            ]);
                        }
                    }
                }
                let mean_var = |vals: &[f64]| -> (f64, f64) {
                    if vals.is_empty() {
                        return (0.0, 0.0);
                    }
                    let m = vals.iter().sum::<f64>() / (vals.len() as f64);
                    let v =
                        vals.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (vals.len() as f64);
                    (m, v)
                };
                let (mean_obj, var_obj) = mean_var(&obj_vals);
                let (mean_bg, var_bg) = mean_var(&bg_vals);
                let contrast_ratio = if mean_bg > 1e-6 {
                    mean_obj / mean_bg
                } else if mean_obj > 0.0 {
                    999.0
                } else {
                    1.0
                };
                let denom_cnr = (0.5 * (var_obj + var_bg)).sqrt();
                let cnr = if denom_cnr > 1e-6 {
                    (mean_obj - mean_bg) / denom_cnr
                } else {
                    0.0
                };
                VoxelPocaVolume {
                    nx: vox_nx,
                    ny: vox_ny,
                    nz: vox_nz,
                    x_min_mm: x_min,
                    x_max_mm: 0.5 * cfg.det_x_mm,
                    y_min_mm: y_min,
                    y_max_mm: 0.5 * cfg.det_y_mm,
                    z_min_mm: z_l1,
                    z_max_mm: z_u2,
                    voxel_size_mm: [vox_dx, vox_dy, vox_dz],
                    embedded_material: cfg.embedded_material,
                    embedded_center_mm: emb_center,
                    embedded_size_mm: emb_size,
                    voxels_populated,
                    max_lambda_mrad2_cm: max_lambda,
                    mean_obj_lambda_mrad2_cm: mean_obj,
                    mean_bg_lambda_mrad2_cm: mean_bg,
                    contrast_ratio,
                    cnr,
                    peak_voxel_center_mm,
                    lambda_mrad2_cm: lambda_vec,
                    counts: vox_counts,
                }
            }),
        })
    } else {
        None
    };

    let mut advisories = Vec::new();
    if let Some(tomo) = &tomography {
        advisories.push(format!(
            "Muon Tomography ({} {:.0} mm, x/X0={:.2}): Highland theta0 = {:.2} mrad, measured RMS_x = {:.2} mrad ({} tracks), PoCA Z = {}.",
            tomo.target_material.label(),
            tomo.target_thick_mm,
            tomo.x_over_x0,
            tomo.analytic_highland_theta0_mrad,
            tomo.measured_rms_theta_x_mrad,
            tomo.tracks_reconstructed,
            tomo.reconstructed_target_z_mm
                .map(|z| format!("{z:+.1} mm"))
                .unwrap_or_else(|| "n/a".to_string())
        ));
    } else if cfg.mode == CoincMode::MuonHodoscope {
        advisories.push(format!(
            "{}-fold Muon Telescope: Omega = {:.4} sr, G = {:.2} cm^2·sr, R_true = {:.3} Hz, R_acc = {:.5} Hz (gate +/-{:.1} ns).",
            n_planes, omega_coinc, geom_factor_cm2_sr, r_true_hz, r_acc_hz, cfg.coincidence_window_ns
        ));
    } else if let Some(fit) = &tof_fit {
        advisories.push(format!(
            "PET Pair: Omega = {:.5} sr, R_true = {:.2} Hz, R_acc = {:.4} Hz, NECR = {:.2} Hz | CTR = {:.1} ps FWHM (LOR {:.1} mm).",
            omega_coinc, r_true_hz, r_acc_hz, necr_hz, fit.fwhm_ps, fit.lor_spatial_fwhm_mm
        ));
    }
    if clipped_pulses > 0 {
        advisories.push(format!(
            "Anode/Readout rail saturation: {clipped_pulses} pulses clipped at {:.0} mV rail (reduce R_f or PMT HV).",
            cfg.rail_mv.max(50.0)
        ));
    }
    if cfg.discriminator == DiscriminatorKind::LeadingEdge {
        advisories.push(
            "Leading-Edge discriminator active: amplitude time-walk broadens TOF (switch to CFD for walk-free timing)."
                .to_string(),
        );
    }

    Ok(CoincReport {
        mode: cfg.mode,
        discriminator: cfg.discriminator,
        scintillator_id: cfg.scintillator_id.clone(),
        sensor_id: cfg.sensor_id.clone(),
        total_primaries: cfg.events,
        geometric_pairs,
        ch1_triggers,
        ch2_triggers,
        true_coincidences,
        accidental_coincidences,
        geometric_acceptance_pct,
        coincidence_efficiency_pct,
        analytic_random_rate_hz: r_acc_hz.max(analytic_rand_hz),
        expected_dt_ns,
        mean_ch1_mv: sum_v1 / n_true_f,
        mean_ch2_mv: sum_v2 / n_true_f,
        clipped_pulses,
        rail_mv: cfg.rail_mv.max(50.0),
        geometry,
        tof_bin_centers_ns,
        tof_counts,
        tof_fit_curve,
        tof_fit,
        scatter_sample,
        tomography,
        hardware_readout,
        advisories,
    })
}

#[cfg(test)]
#[path = "cosmic_flux_tests.rs"]
mod cosmic_flux_tests;

#[cfg(test)]
#[path = "accidental_tests.rs"]
mod accidental_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn load_test_catalog() -> Catalog {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        Catalog::load_from_dir(&root.join("library")).unwrap()
    }

    #[test]
    fn pet_tof_centroid_shifts_by_exact_two_z_over_c() {
        let cat = load_test_catalog();
        let mut cfg0 = CoincConfig::default_pet_511();
        cfg0.events = 8000;
        cfg0.source_offset_mm = 0.0;
        let r0 = run_coincidence_sim(&cat, &cfg0).unwrap();

        let mut cfg45 = cfg0.clone();
        cfg45.source_offset_mm = 45.0; // -2 * 45 / 299.792 = -0.3002 ns
        let r45 = run_coincidence_sim(&cat, &cfg45).unwrap();

        let mu0 = r0.tof_fit.expect("PET centered fit").mean_dt_ns;
        let mu45 = r45.tof_fit.expect("PET shifted fit").mean_dt_ns;
        let shift = mu45 - mu0;
        let expected = -2.0 * 45.0 / C_MM_PER_NS;
        assert!(
            (shift - expected).abs() < 0.06,
            "TOF shift {shift:.4} ns vs exact {expected:.4} ns"
        );
    }

    #[test]
    fn optical_transit_sigma_zero_is_identity_and_nonzero_broadens_tof() {
        let cat = load_test_catalog();
        let mut base = CoincConfig::default_pet_511();
        base.events = 8000;
        let ref_fit = run_coincidence_sim(&cat, &base).unwrap().tof_fit.unwrap();
        // explicit zero and an independent repeat give the identical fit (same seed)
        let mut zero = base.clone();
        zero.optical_transit_sigma_ns = 0.0;
        let z = run_coincidence_sim(&cat, &zero).unwrap().tof_fit.unwrap();
        assert_eq!(ref_fit.sigma_ns.to_bits(), z.sigma_ns.to_bits());
        assert_eq!(ref_fit.mean_dt_ns.to_bits(), z.mean_dt_ns.to_bits());
        // The baseline PET TOF σ (~0.58 ns) is geometry dominated and σ_opt enters as σ/√N_pe, so
        // a physical ~0.1 ns changes nothing measurable; use an exaggerated 60 ns as a lever.
        let mut wide = base.clone();
        wide.optical_transit_sigma_ns = 60.0;
        let w1 = run_coincidence_sim(&cat, &wide).unwrap().tof_fit.unwrap();
        let w2 = run_coincidence_sim(&cat, &wide).unwrap().tof_fit.unwrap();
        assert_eq!(w1.sigma_ns.to_bits(), w2.sigma_ns.to_bits());
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.1] {
            let mut c = base.clone();
            c.optical_transit_sigma_ns = bad;
            let e = run_coincidence_sim(&cat, &c).unwrap_err();
            assert!(e.contains("optical_transit_sigma_ns"), "{bad}: {e}");
        }
        assert!(
            w1.sigma_ns > 1.5 * ref_fit.sigma_ns,
            "σ {} must exceed 1.5x baseline {}",
            w1.sigma_ns,
            ref_fit.sigma_ns
        );
    }

    #[test]
    fn muon_hodoscope_measures_downward_tof_and_geometric_acceptance() {
        let cat = load_test_catalog();
        let mut near = CoincConfig::default_muon_hodoscope();
        near.events = 6000;
        near.separation_mm = 200.0;
        let r_near = run_coincidence_sim(&cat, &near).unwrap();

        let mut far = near.clone();
        far.separation_mm = 600.0;
        let r_far = run_coincidence_sim(&cat, &far).unwrap();

        assert!(
            r_near.geometric_acceptance_pct > r_far.geometric_acceptance_pct,
            "Closer paddles must have higher geometric acceptance"
        );
        let fit_far = r_far.tof_fit.expect("Muon TOF fit must succeed");
        assert!(
            fit_far.mean_dt_ns > 1.8 && fit_far.mean_dt_ns < 3.0,
            "600 mm downward muon TOF expected ~2.1 ns, got {:.3} ns",
            fit_far.mean_dt_ns
        );
    }

    #[test]
    fn random_coincidence_rate_matches_2_tau_r1_r2() {
        let r = analytic_random_coincidence_hz(20.0, 1000.0, 1000.0);
        // 2 * 20e-9 * 1e6 = 0.04 Hz
        assert!((r - 0.04).abs() < 1e-12);
        let r3 = analytic_triple_random_hz(20.0, 1000.0, 1000.0, 1000.0);
        // 3 * (20e-9)^2 * 1e9 = 1.2e-6 Hz (benchmark m3; was 4.8e-6 with 3 (2 tau)^2)
        assert!((r3 - 1.2e-6).abs() < 1e-12);
    }

    #[test]
    fn solid_angle_and_multi_detector_rates_match_exact_geometry() {
        // Far-field limit: 10x10 mm at d=1000 mm -> Omega ~= 100 / 1e6 = 1e-4 sr
        let om_far = rect_solid_angle_sr(10.0, 10.0, 1000.0);
        assert!((om_far - 1e-4).abs() / 1e-4 < 0.001);
        // Cube face (a=b=2d) subtends exact 4*pi/6 = 2*pi/3 sr
        let om_cube = rect_solid_angle_sr(20.0, 20.0, 10.0);
        assert!((om_cube - 2.0 * PI / 3.0).abs() < 1e-9);

        let cat = load_test_catalog();
        let mut pet = CoincConfig::default_pet_511();
        pet.events = 4000;
        pet.det_x_mm = 10.0;
        pet.det_y_mm = 10.0;
        pet.separation_mm = 200.0;
        pet.source_activity_bq = 1_000_000.0;
        let rep = run_coincidence_sim(&cat, &pet).unwrap();
        assert!(
            rep.geometry.solid_angle_coinc_sr > 0.009 && rep.geometry.solid_angle_coinc_sr < 0.011
        );
        assert!(rep.geometry.r_true_hz > 100.0);
        let expected_acc = analytic_random_coincidence_hz(
            pet.coincidence_window_ns,
            rep.geometry.r1_singles_hz,
            rep.geometry.r2_singles_hz,
        );
        assert!((rep.geometry.r_acc_hz - expected_acc).abs() < 1e-12);
    }

    #[test]
    fn tof_gaussian_fit_achieves_high_r_squared_and_rail_clips_large_pmt_pulses() {
        // 1. Exact synthetic Gaussian + flat random background across 60 bins (sigma = 10 bins, where +/-10 bin truncation previously broke R^2 to ~0.17)
        let centers: Vec<f64> = (0..60).map(|i| -3.0 + (i as f64 + 0.5) * 0.1).collect();
        let counts: Vec<u32> = centers
            .iter()
            .map(|&x| (12.0 + 240.0 * (-0.5 * ((x - 0.15) / 0.95).powi(2)).exp()).round() as u32)
            .collect();
        let (fit, _) = fit_tof_histogram(&centers, &counts);
        let fit = fit.expect("Gaussian fit must succeed");
        assert!(
            fit.r_squared > 0.99,
            "Expected R^2 > 0.99 on clean Gaussian + baseline, got {:.4}",
            fit.r_squared
        );
        assert!(
            (fit.sigma_ns - 0.95).abs() < 0.04,
            "Expected unbiased sigma ~0.95 ns, got {:.4}",
            fit.sigma_ns
        );

        // 2. Full MC PET and N2014 Muon Hodoscope R^2 + rail clipping check
        let cat = load_test_catalog();
        let mut pet = CoincConfig::default_pet_511();
        pet.events = 20_000;
        let r_pet = run_coincidence_sim(&cat, &pet).unwrap();
        let pet_r2 = r_pet.tof_fit.unwrap().r_squared;
        assert!(
            pet_r2 > 0.94,
            "Expected PET TOF Gaussian R^2 > 0.94, got {pet_r2:.4}"
        );

        let mut muon = CoincConfig::default_muon_hodoscope();
        muon.sensor_id = "nnvt.n2014".to_string();
        muon.events = 6_000;
        muon.rail_mv = 2500.0;
        let r_muon = run_coincidence_sim(&cat, &muon).unwrap();
        assert!(
            r_muon.clipped_pulses > 0,
            "High-gain N2014 MIP pulses should hit 2500 mV rail"
        );
        assert!(
            r_muon
                .scatter_sample
                .iter()
                .all(|p| p[0] <= 2500.0 + 1e-6 && p[1] <= 2500.0 + 1e-6),
            "All scatter pulse amplitudes must be clamped at rail_mv"
        );
    }

    #[test]
    fn muon_tomography_orders_rms_pb_gt_fe_gt_al_and_locates_poca_target() {
        let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("library");
        let cat = Catalog::load_from_dir(&lib).unwrap();

        let run_mat = |mat: TomographyMaterial| {
            let mut cfg = CoincConfig::default_muon_tomography();
            cfg.events = 6_000;
            cfg.target_material = mat;
            cfg.target_thick_mm = 50.0;
            cfg.muon_momentum_mev_c = 3000.0;
            let rep = run_coincidence_sim(&cat, &cfg).unwrap();
            rep.tomography.expect("TomographyReport expected")
        };

        let pb = run_mat(TomographyMaterial::Pb);
        let fe = run_mat(TomographyMaterial::Fe);
        let al = run_mat(TomographyMaterial::Al);

        assert!(
            pb.tracks_reconstructed > 150,
            "pb tracks={}",
            pb.tracks_reconstructed
        );
        assert!(
            pb.measured_rms_theta_x_mrad > fe.measured_rms_theta_x_mrad
                && fe.measured_rms_theta_x_mrad > al.measured_rms_theta_x_mrad,
            "Measured Highland RMS ordering violated: Pb={:.2}, Fe={:.2}, Al={:.2} mrad",
            pb.measured_rms_theta_x_mrad,
            fe.measured_rms_theta_x_mrad,
            al.measured_rms_theta_x_mrad
        );
        let z_rec = pb.reconstructed_target_z_mm.expect("PoCA Z expected");
        assert!(
            z_rec.abs() < 25.0,
            "PoCA Z centroid should locate target near z=0 mm, got {z_rec:.2} mm"
        );
    }

    #[test]
    fn hardware_readout_chain_models_pulse_stretcher_and_stm32_deadtime() {
        let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("library");
        let cat = Catalog::load_from_dir(&lib).unwrap();

        let mut cfg = CoincConfig::default_pet_511();
        cfg.events = 2_000;
        cfg.source_activity_bq = 20_000_000.0;
        cfg.background_rate_hz = 200_000.0;
        cfg.pulse_stretch_ns = 30.0;
        cfg.min_and_overlap_ns = 3.0;
        cfg.mcu_capture_latency_us = 20.0;

        let rep = run_coincidence_sim(&cat, &cfg).unwrap();
        let hw = rep
            .hardware_readout
            .expect("HardwareReadoutReport expected");
        assert!((hw.effective_resolving_window_ns - 27.0).abs() < 1e-9);
        assert!(hw.and_gate_events > 0);
        assert!(hw.and_gate_rate_hz > hw.mcu_captured_rate_hz);
        assert!(hw.mcu_dead_time_loss_pct > 0.0);
    }

    #[test]
    fn voxel_poca_reconstructs_embedded_pb_block_inside_concrete_with_high_cnr() {
        let lib = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("library");
        let cat = Catalog::load_from_dir(&lib).unwrap();

        let mut cfg = CoincConfig::default_muon_tomography();
        cfg.events = 12_000;
        cfg.target_material = TomographyMaterial::Concrete;
        cfg.target_thick_mm = 100.0;
        cfg.embedded_material = Some(TomographyMaterial::Pb);
        cfg.embedded_center_mm = [25.0, -10.0, 10.0];
        cfg.embedded_size_mm = [60.0, 60.0, 60.0];
        cfg.muon_momentum_mev_c = 3000.0;
        cfg.voxel_dims = [16, 16, 12];

        let rep = run_coincidence_sim(&cat, &cfg).unwrap();
        let tomo = rep.tomography.expect("TomographyReport expected");
        let vox = tomo.voxel_poca.expect("VoxelPocaVolume expected");
        assert_eq!(vox.lambda_mrad2_cm.len(), 16 * 16 * 12);
        assert!(vox.voxels_populated > 50);
        assert!(
            vox.mean_obj_lambda_mrad2_cm > vox.mean_bg_lambda_mrad2_cm * 2.0,
            "Embedded Pb lambda ({:.2}) must exceed Concrete background ({:.2}) by >2x",
            vox.mean_obj_lambda_mrad2_cm,
            vox.mean_bg_lambda_mrad2_cm
        );
        assert!(
            vox.cnr > 1.0,
            "Embedded Pb block should yield positive CNR > 1.0, got {:.2}",
            vox.cnr
        );
        let pk = vox.peak_voxel_center_mm.expect("peak voxel expected");
        assert!(
            (pk[0] - 25.0).abs() < 45.0
                && (pk[1] - (-10.0)).abs() < 45.0
                && (pk[2] - 10.0).abs() < 45.0,
            "Peak voxel {pk:?} should fall near embedded Pb block [25, -10, 10] mm"
        );
    }

    #[test]
    fn serialized_mode_names_match_the_labels_the_ui_uses() {
        for mode in [
            CoincMode::MuonHodoscope,
            CoincMode::Pet511,
            CoincMode::MuonTomography,
        ] {
            let json = serde_json::to_string(&mode).unwrap();
            assert_eq!(json, format!("\"{}\"", mode.label()));
        }
        let old: CoincMode = serde_json::from_str("\"pet511\"").unwrap();
        assert_eq!(old, CoincMode::Pet511);
    }
}
