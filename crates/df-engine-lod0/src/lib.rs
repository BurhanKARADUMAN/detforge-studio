pub mod deadtime;
pub mod mca;
pub mod shielding;
pub mod source;
pub mod timing;

pub use deadtime::{
    apply_dead_time_and_pileup, apply_dead_time_and_pileup_cow, build_dead_time_curve,
    dead_time_loss_pct, observed_rate, observed_rate_non_paralyzable, observed_rate_paralyzable,
    solid_angle_fraction, DeadTimeCurvePoint, DeadTimeReport, DeadTimeSimParams,
};
use df_catalog::LoadedComponent;
use df_core::{Rng, TabulatedCurve, ELECTRON_MASS_KEV, E_CHARGE, K_BOLTZMANN};
use df_schema::ComponentCategory;
pub use df_schema::{
    builtin_isotopes, lookup_isotope, DeadTimeModel, IsotopeLine, IsotopeMixEntry, IsotopeSpec,
    ShieldLayer, ShieldMaterial,
};
use serde::{Deserialize, Serialize};
pub use shielding::{
    compute_shielding_report, hvl_mm, linear_attenuation_per_cm, mass_attenuation_cm2_g,
    slab_transmission, stack_transmission, tvl_mm, ShieldLayerReport, ShieldLineTransmission,
    ShieldingReport,
};
use std::f64::consts::PI;

pub use mca::{compute_mca_spectrum, GaussianPeakFit, McaSpectrum, GAUSSIAN_FWHM_FACTOR};
pub use source::{nuclide_lines, SourceKind, SourceModel};

/// Bump on ANY change that alters LOD-0 numerical output, so stale cache entries are never reused.
pub const ENGINE_VERSION: &str = "lod0-2026.12.07-em-merge";

/// Events per random-number block. Every block draws from its own stream
/// (`Rng::stream(seed, block)`), so results do not depend on the number of threads.
/// Changing it changes every LOD-0 result (bump [`ENGINE_VERSION`]).
pub const RNG_BLOCK: usize = 4096;

/// Maps `items` in parallel, block by block, with one RNG stream per block (order preserved).
pub(crate) fn map_blocks<T: Sync, U: Send>(
    items: &[T],
    seed: u64,
    f: impl Fn(&mut Rng, &T) -> U + Sync,
) -> Vec<U> {
    use rayon::prelude::*;
    let blocks: Vec<Vec<U>> = items
        .par_chunks(RNG_BLOCK)
        .enumerate()
        .map(|(b, chunk)| {
            let mut rng = Rng::stream(seed, b as u64);
            let mut local = Vec::with_capacity(chunk.len());
            for it in chunk {
                local.push(f(&mut rng, it));
            }
            local
        })
        .collect();
    let mut out = Vec::with_capacity(items.len());
    for b in blocks {
        out.extend(b);
    }
    out
}

/// Placeholder amplifier output swing limit \[mV\]. To be moved into the project schema.
pub const DEFAULT_OUTPUT_RAIL_MV: f64 = 3300.0;

/// Percentage of pulse peaks within 8% of the output rail (clipped or compressed).
pub fn clipped_fraction_pct(peaks_mv: &[f64], rail_mv: f64) -> f64 {
    if peaks_mv.is_empty() {
        return 0.0;
    }
    let n = peaks_mv.iter().filter(|&&v| v >= rail_mv * 0.92).count();
    100.0 * n as f64 / peaks_mv.len() as f64
}

/// Hard output-swing limit: returns (clamped value, whether it was clipped).
pub fn apply_output_rail(v_mv: f64, rail_mv: f64) -> (f64, bool) {
    if v_mv > rail_mv {
        (rail_mv, true)
    } else {
        (v_mv, false)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportEvent {
    pub event_id: usize,
    pub edep_kev: f64,
    pub interaction: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransportArtifact {
    pub engine: String,
    pub source_energy_kev: f64,
    pub crystal_thickness_mm: f64,
    pub interacting_events: usize,
    pub total_primaries: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isotope: Option<String>,
    pub events: Vec<TransportEvent>,
    /// Fraction of 4π the primaries were emitted into (isotropic sources; 1 for beams).
    #[serde(default = "one_f64")]
    pub geometric_efficiency: f64,
}

fn one_f64() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorPulseEvent {
    pub event_id: usize,
    pub n_optical_photons: u64,
    pub n_fired_or_pe: u64,
    pub total_charge_pc: f64,
    pub tau_rise_ns: f64,
    pub tau_fall_ns: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SensorArtifact {
    pub sensor_id: String,
    pub effective_qe_or_pde: f64,
    /// Model state the events were simulated at (temperature, overvoltage, rates).
    #[serde(default)]
    pub operating_point: Option<SensorOperatingPoint>,
    #[serde(default)]
    pub effective_gain: f64,
    #[serde(default)]
    pub tts_sigma_ns: f64,
    pub events: Vec<SensorPulseEvent>,
}

/// Effective sensor parameters at the simulated temperature and bias.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SensorOperatingPoint {
    pub temperature_k: f64,
    /// SiPM: breakdown voltage at `temperature_k` (None for PMTs or without `breakdown_v`).
    pub breakdown_v: Option<f64>,
    pub overvoltage_v: Option<f64>,
    pub gain: f64,
    pub crosstalk_prob: f64,
    /// Spectrally averaged PDE/QE including the bias scaling.
    pub pde_effective: f64,
    pub dark_count_rate_kcps: f64,
    pub afterpulse_prob: f64,
    /// Mean dark counts inside the integration window, per event.
    pub dark_counts_per_event: f64,
    pub num_microcells: Option<u64>,
    /// PMT: SPE peak-to-valley ratio (None if the valley is empty or for SiPMs).
    #[serde(default)]
    pub spe_peak_to_valley: Option<f64>,
    /// PMT: fraction of under-amplified photoelectrons.
    #[serde(default)]
    pub underamplified_fraction: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ElectronicsArtifact {
    pub backend: String,
    pub feedback_r_ohm: f64,
    pub bandwidth_mhz: f64,
    pub baseline_noise_rms_mv: f64,
    pub peak_voltages_mv: Vec<f64>,
    /// Output swing limit used for this run \[mV\]; 0 means unknown (older artifacts).
    #[serde(default)]
    pub output_rail_mv: f64,
    pub sample_t_ns: Vec<f64>,
    pub sample_current_ua: Vec<f64>,
    pub sample_voltage_mv: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpectralFeatureMarker {
    pub kind: String,
    pub label: String,
    pub energy_kev: f64,
    pub position_mv: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisArtifact {
    pub mca: McaSpectrum,
    pub detected_fraction_pct: f64,
    pub mean_charge_pc: f64,
    pub mean_peak_mv: f64,
    pub baseline_noise_rms_mv: f64,
    pub effective_qe_or_pde: f64,
    #[serde(default)]
    pub clipped_fraction_pct: f64,
    #[serde(default)]
    pub energy_scale_kev_per_mv: f64,
    #[serde(default)]
    pub primary_energy_kev: f64,
    #[serde(default)]
    pub spectral_markers: Vec<SpectralFeatureMarker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_time: Option<DeadTimeReport>,
}

// ------------------------------------------------------------------ sampling helpers

/// Binomial(n, p). Exact waiting-time sampling when n*min(p,1-p) < 30, otherwise a rounded
/// normal approximation (relative variance error O(1/(n p q))).
fn sample_binomial(rng: &mut Rng, n: u64, p: f64) -> u64 {
    if n == 0 || !p.is_finite() || p <= 0.0 {
        return 0;
    }
    if p >= 1.0 {
        return n;
    }
    let (q, flipped) = if p > 0.5 { (1.0 - p, true) } else { (p, false) };
    let nf = n as f64;
    let k = if nf * q < 30.0 {
        let ln_1mq = (-q).ln_1p();
        let (mut k, mut pos) = (0u64, 0.0_f64);
        loop {
            pos += (rng.next_f64().ln() / ln_1mq).floor() + 1.0;
            if pos > nf {
                break k;
            }
            k += 1;
        }
    } else {
        rng.next_normal(nf * q, (nf * q * (1.0 - q)).sqrt())
            .round()
            .clamp(0.0, nf) as u64
    };
    if flipped {
        n - k
    } else {
        k
    }
}

/// Number of distinct cells hit when `n_hits` photoelectrons land uniformly on `n_cells`.
/// Exact simulation for small counts; otherwise normal with the exact fixed-n mean and variance
/// Var = N p1 + N(N-1) p2 - N^2 p1^2, p1 = (1-1/N)^n, p2 = (1-2/N)^n.
fn sample_occupied_cells(rng: &mut Rng, n_hits: u64, n_cells: u64) -> u64 {
    if n_hits == 0 || n_cells == 0 {
        return 0;
    }
    let nc = n_cells as f64;
    if n_hits <= 200 {
        let n = n_hits as usize;
        let mut ids = [0u64; 200];
        for slot in &mut ids[..n] {
            *slot = (rng.next_f64() * nc) as u64;
        }
        let slice = &mut ids[..n];
        slice.sort_unstable();
        let mut unique = 1u64;
        for w in slice.windows(2) {
            if w[1] != w[0] {
                unique += 1;
            }
        }
        return unique;
    }
    let n = n_hits as f64;
    let p1 = (n * (-1.0 / nc).ln_1p()).exp();
    let p2 = (n * (-2.0 / nc).ln_1p()).exp();
    let mean = nc * (1.0 - p1);
    let var = (nc * p1 + nc * (nc - 1.0) * p2 - nc * nc * p1 * p1).max(0.0);
    rng.next_normal(mean, var.sqrt())
        .round()
        .clamp(0.0, nc.min(n)) as u64
}

/// Total avalanches after optical crosstalk: Borel-Tanner total progeny of `primaries`
/// subcritical Poisson(lambda) branching processes (mean n/(1-l), variance n l/(1-l)^3).
fn sample_crosstalk_total(rng: &mut Rng, primaries: u64, lambda: f64) -> u64 {
    if primaries == 0 || lambda <= 0.0 {
        return primaries;
    }
    if primaries <= 50 {
        let mut total = 0u64;
        for _ in 0..primaries {
            let mut pending = 1u64;
            while pending > 0 {
                pending -= 1;
                total += 1;
                pending += rng.next_poisson(lambda);
            }
        }
        return total;
    }
    let n = primaries as f64;
    let mean = n / (1.0 - lambda);
    let var = n * lambda / (1.0 - lambda).powi(3);
    rng.next_normal(mean, var.sqrt()).round().max(n) as u64
}

struct SipmModel {
    n_cells: u64,
    crosstalk: f64,
    q_single_c: f64,
    gain_spread: f64,
}

/// Dark-count and afterpulse parameters for one run (all zero = disabled).
struct SipmNoise {
    dark_mean: f64,
    ap_prob: f64,
    ap_weight: f64,
}

/// SiPM response including dark counts (extra primary avalanches) and afterpulses
/// (Binomial over primary fired cells, each worth `ap_weight` of one cell's charge).
fn sipm_charge_with_noise(
    rng: &mut Rng,
    n_pe: u64,
    m: &SipmModel,
    noise: &SipmNoise,
) -> (u64, f64) {
    let n_dark = rng.next_poisson(noise.dark_mean);
    let (fired, mut q) = sipm_charge(rng, n_pe + n_dark, m);
    if noise.ap_prob > 0.0 {
        let n_ap = sample_binomial(rng, fired, noise.ap_prob);
        q += (n_ap as f64) * noise.ap_weight * m.q_single_c;
    }
    (fired, q)
}

/// PMT single-photoelectron (SPE) model: a Polya/Gamma main peak (relative width `spread`) plus
/// an exponential under-amplified component (fraction `f_under`, mean `mu_under` × main peak).
/// `q_main_c` is chosen so the mean SPE charge equals gain · e.
struct PmtModel {
    q_main_c: f64,
    spread: f64,
    f_under: f64,
    mu_under: f64,
}

impl PmtModel {
    fn new(q_mean_c: f64, spread: f64, f_under: f64, mu_under: f64) -> Self {
        let f_under = f_under.clamp(0.0, 1.0);
        let mu_under = mu_under.clamp(1e-3, 1.0);
        PmtModel {
            q_main_c: q_mean_c / ((1.0 - f_under) + f_under * mu_under),
            spread,
            f_under,
            mu_under,
        }
    }

    /// SPE charge density at `q` [1/C].
    fn spe_pdf(&self, q: f64) -> f64 {
        if q < 0.0 {
            return 0.0;
        }
        let mut p = 0.0;
        if self.f_under < 1.0 && self.spread > 0.0 {
            let k = 1.0 / (self.spread * self.spread);
            let theta = self.q_main_c / k;
            let x = q / theta;
            let ln = (k - 1.0) * x.ln() - x - ln_gamma(k) - theta.ln();
            p += (1.0 - self.f_under) * if q > 0.0 { ln.exp() } else { 0.0 };
        }
        if self.f_under > 0.0 {
            let m = self.mu_under * self.q_main_c;
            p += self.f_under * (-q / m).exp() / m;
        }
        p
    }

    /// Peak-to-valley ratio of the SPE spectrum (no pedestal). None when the valley is empty
    /// (no under-amplified component and a Gamma peak that starts at zero density).
    fn peak_to_valley(&self) -> Option<f64> {
        if self.spread <= 0.0 || self.f_under >= 1.0 {
            return None;
        }
        let n = 4000;
        let qs: Vec<f64> = (1..=n)
            .map(|i| 3.0 * self.q_main_c * i as f64 / n as f64)
            .collect();
        let ps: Vec<f64> = qs.iter().map(|&q| self.spe_pdf(q)).collect();
        // main peak: maximum above 30 % of the main-peak charge
        let start = n * 3 / 30;
        let (ip, &peak) = ps[start..]
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, p)| (i + start, p))?;
        let valley = ps[..ip].iter().copied().fold(f64::INFINITY, f64::min);
        (valley > peak * 1e-9).then(|| peak / valley)
    }

    /// Total charge of `n` photoelectrons [C]: exact sum of n SPE draws.
    fn charge(&self, rng: &mut Rng, n: u64) -> f64 {
        if n == 0 {
            return 0.0;
        }
        let n_under = sample_binomial(rng, n, self.f_under);
        let n_main = n - n_under;
        let mut q = 0.0;
        if n_main > 0 {
            q += if self.spread > 0.0 {
                let s2 = self.spread * self.spread;
                rng.next_gamma(n_main as f64 / s2, self.q_main_c * s2)
            } else {
                n_main as f64 * self.q_main_c
            };
        }
        if n_under > 0 {
            q += rng.next_gamma(n_under as f64, self.mu_under * self.q_main_c);
        }
        q
    }
}

/// ln Γ(x) for x > 0 (Lanczos, |rel. error| < 1e-13).
fn ln_gamma(x: f64) -> f64 {
    const G: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    if x < 0.5 {
        return (PI / (PI * x).sin()).ln() - ln_gamma(1.0 - x);
    }
    let x = x - 1.0;
    let mut a = G[0];
    let t = x + 7.5;
    for (i, g) in G.iter().enumerate().skip(1) {
        a += g / (x + i as f64);
    }
    0.5 * (2.0 * PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

/// SiPM response to `n_pe` photoelectrons: (fired cells, collected charge [C]).
fn sipm_charge(rng: &mut Rng, n_pe: u64, m: &SipmModel) -> (u64, f64) {
    let fired = sample_occupied_cells(rng, n_pe, m.n_cells);
    let total = sample_crosstalk_total(rng, fired, m.crosstalk).min(m.n_cells);
    let q = if total > 0 && m.gain_spread > 0.0 {
        let s2 = m.gain_spread * m.gain_spread;
        rng.next_gamma(total as f64 / s2, m.q_single_c * s2)
    } else {
        (total as f64) * m.q_single_c
    };
    (fired, q)
}

// ------------------------------------------------------------------ transport

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiasScaling {
    pub gain: f64,
    pub crosstalk: f64,
    pub pde: f64,
}

/// SiPM scaling factors relative to the datasheet operating point.
/// gain, crosstalk ~ Vov; PDE ~ 1 - exp(-Vov/Vc). Vc is an unvalidated default.
pub fn sipm_bias_scaling(bias_v: f64, v_br: f64, nominal_ov: f64, vc: f64) -> BiasScaling {
    let nominal_ov = nominal_ov.max(1e-6);
    let vc = vc.max(1e-6);
    let ov = (bias_v - v_br).max(0.0);
    BiasScaling {
        gain: ov / nominal_ov,
        crosstalk: ov / nominal_ov,
        pde: (1.0 - (-ov / vc).exp()) / (1.0 - (-nominal_ov / vc).exp()),
    }
}

/// SiPM breakdown voltage at temperature `t_k`: linear in T with `coeff_mv_per_k`
/// (datasheet "temperature coefficient of V_br"); `v_br_ref` is the value at `t_ref_k`.
pub fn breakdown_at_temperature(v_br_ref: f64, coeff_mv_per_k: f64, t_k: f64, t_ref_k: f64) -> f64 {
    v_br_ref + coeff_mv_per_k * 1e-3 * (t_k - t_ref_k)
}
/// Reference temperature of the EC-calibrated SiPM dark count rate (FleX-RAY #3 fit, 20 degC).
pub const FLEXRAY_DCR_REFERENCE_K: f64 = 293.15;

/// Dark-count-rate factor relative to `t_ref_k`: doubles every `doubling_k` kelvin
/// (thermal generation). `doubling_k <= 0` disables the temperature dependence.
pub fn dcr_temperature_factor(t_k: f64, t_ref_k: f64, doubling_k: f64) -> f64 {
    if doubling_k > 0.0 {
        ((t_k - t_ref_k) / doubling_k).exp2()
    } else {
        1.0
    }
}

/// Maximum energy transferred to the electron in one Compton scatter [keV].
pub fn compton_edge_kev(energy_kev: f64) -> f64 {
    let alpha = energy_kev / ELECTRON_MASS_KEV;
    energy_kev * (2.0 * alpha / (1.0 + 2.0 * alpha))
}

/// 180-degree Compton backscattered photon energy \[keV\]:
/// E_bs = E - E_C = E / (1 + 2 E / (m_e c^2)).
pub fn backscatter_peak_kev(energy_kev: f64) -> f64 {
    let alpha = energy_kev / ELECTRON_MASS_KEV;
    energy_kev / (1.0 + 2.0 * alpha)
}

/// Klein-Nishina sampled Compton energy deposit \[keV\].
///
/// Uses the exact Butcher-Messel / Geant4 importance sampler in `eps = E'/E`
/// (`dσ/dε ∝ (1/ε + ε) * [1 - ε sin²θ / (1 + ε²)]`), which keeps acceptance
/// at least 50% (typically 70%–95%) at all photon energies from 1 eV to 10^15 eV
/// instead of degrading as `O(ln(α)/α)` at high energy.
pub fn sample_compton_edep_kev(rng: &mut Rng, energy_kev: f64) -> f64 {
    if !energy_kev.is_finite() || energy_kev <= 0.0 {
        return 0.0;
    }
    let alpha = energy_kev / ELECTRON_MASS_KEV;
    if alpha < 1e-6 {
        // Thomson limit: dσ/dcosθ ∝ 1 + cos²θ (acceptance = 2/3)
        loop {
            let c = 2.0 * rng.next_f64() - 1.0;
            if 2.0 * rng.next_f64() <= 1.0 + c * c {
                let eps = 1.0 / (1.0 + alpha * (1.0 - c));
                return (energy_kev * (1.0 - eps)).max(0.0);
            }
        }
    }
    let eps0 = 1.0 / (1.0 + 2.0 * alpha);
    let a1 = (1.0 + 2.0 * alpha).ln();
    let a2 = 0.5 * (1.0 - eps0 * eps0);
    let p1 = a1 / (a1 + a2);
    loop {
        let eps = if rng.next_f64() < p1 {
            (-a1 * rng.next_f64()).exp()
        } else {
            (eps0 * eps0 + (1.0 - eps0 * eps0) * rng.next_f64()).sqrt()
        };
        let t = ((1.0 - eps) / (alpha * eps)).clamp(0.0, 2.0);
        let sin2 = (t * (2.0 - t)).max(0.0);
        let g = 1.0 - (eps * sin2) / (1.0 + eps * eps);
        if rng.next_f64() <= g {
            return (energy_kev * (1.0 - eps)).max(0.0);
        }
    }
}

/// Longest photon history (photoelectric / Compton / Rayleigh steps) followed by the LOD-0 walk.
const MAX_COMPTON_CHAIN: usize = 16;

/// Standard atomic masses [g/mol] for the elements that occur in detector materials.
const ATOMIC_MASS: &[(u32, f64)] = &[
    (1, 1.008),
    (6, 12.011),
    (7, 14.007),
    (8, 15.999),
    (9, 18.998),
    (11, 22.990),
    (14, 28.085),
    (17, 35.45),
    (20, 40.078),
    (30, 65.38),
    (32, 72.630),
    (35, 79.904),
    (39, 88.906),
    (48, 112.414),
    (52, 127.60),
    (53, 126.904),
    (55, 132.905),
    (57, 138.905),
    (58, 140.116),
    (64, 157.25),
    (71, 174.967),
    (74, 183.84),
    (81, 204.38),
    (82, 207.2),
    (83, 208.980),
];

/// Photon wavelength constant h c [keV cm].
const HC_KEV_CM: f64 = 1.239_841_98e-7;

/// Molière's fit to the Thomas–Fermi screening function, φ(r) = Σ αᵢ exp(−bᵢ r / a).
const MOLIERE_ALPHA: [f64; 3] = [0.35, 0.55, 0.10];
const MOLIERE_B: [f64; 3] = [0.3, 1.2, 6.0];

/// Atomic form factor F(x, Z) of the Molière–Thomas–Fermi atom; x = sin(θ/2)/λ [1/cm].
/// F(q) = Z Σ αᵢ / (1 + (q a / bᵢ)²), q = 4π x, a = 0.88534 a₀ Z^(−1/3).
pub fn moliere_form_factor(x_per_cm: f64, z: f64) -> f64 {
    let a_cm = 0.885_34 * 0.529_177_21e-8 / z.cbrt();
    let qa = 4.0 * std::f64::consts::PI * x_per_cm * a_cm;
    z * MOLIERE_ALPHA
        .iter()
        .zip(MOLIERE_B)
        .map(|(al, b)| al / (1.0 + (qa / b) * (qa / b)))
        .sum::<f64>()
}

/// Rayleigh angular sampler for a compound: cumulative of Σ nᵢ Fᵢ²(x) in s = x² (energy
/// independent; d cosθ ∝ ds), inverted per photon and thinned with the Thomson (1 + cos²θ) factor.
#[derive(Debug, Clone)]
pub struct RayleighSampler {
    s: Vec<f64>,
    cum: Vec<f64>,
}

impl RayleighSampler {
    /// `mass_fractions`: (Z, w). None if empty or an element has no tabulated atomic mass.
    pub fn new(mass_fractions: &[(u32, f64)]) -> Option<Self> {
        let atoms: Vec<(f64, f64)> = mass_fractions
            .iter()
            .map(|&(z, w)| {
                let a = ATOMIC_MASS.iter().find(|(zz, _)| *zz == z)?.1;
                Some((z as f64, w / a))
            })
            .collect::<Option<_>>()?;
        if atoms.is_empty() {
            return None;
        }
        let f2 = |s: f64| -> f64 {
            let x = s.sqrt();
            atoms
                .iter()
                .map(|&(z, n)| n * moliere_form_factor(x, z).powi(2))
                .sum()
        };
        // x from 1e5 to 1e11 1/cm (λ of a 10 MeV photon ≈ 1.2e-11 cm), log spaced
        let n = 600;
        let mut s = vec![0.0];
        s.extend((0..=n).map(|i| (1e5f64 * 1e6f64.powf(i as f64 / n as f64)).powi(2)));
        let mut cum = vec![0.0; s.len()];
        for i in 1..s.len() {
            cum[i] = cum[i - 1] + 0.5 * (f2(s[i - 1]) + f2(s[i])) * (s[i] - s[i - 1]);
        }
        Some(RayleighSampler { s, cum })
    }

    fn cum_at(&self, s: f64) -> f64 {
        let i = self
            .s
            .partition_point(|&v| v <= s)
            .clamp(1, self.s.len() - 1);
        let t = ((s - self.s[i - 1]) / (self.s[i] - self.s[i - 1])).clamp(0.0, 1.0);
        self.cum[i - 1] + t * (self.cum[i] - self.cum[i - 1])
    }

    /// cos(θ) of a coherently scattered photon of `energy_kev`.
    pub fn sample_cos(&self, rng: &mut Rng, energy_kev: f64) -> f64 {
        let k = energy_kev / HC_KEV_CM;
        let s_max = k * k;
        let total = self.cum_at(s_max);
        loop {
            let target = rng.next_f64() * total;
            let i = self
                .cum
                .partition_point(|&v| v <= target)
                .clamp(1, self.cum.len() - 1);
            let span = self.cum[i] - self.cum[i - 1];
            let t = if span > 0.0 {
                (target - self.cum[i - 1]) / span
            } else {
                0.0
            };
            let s = (self.s[i - 1] + t * (self.s[i] - self.s[i - 1])).min(s_max);
            let c = 1.0 - 2.0 * s / s_max;
            if 2.0 * rng.next_f64() < 1.0 + c * c {
                return c;
            }
        }
    }
}

/// Mass fractions from component parameters `mass_fraction_z<Z>`.
pub fn mass_fractions(scint: &LoadedComponent) -> Vec<(u32, f64)> {
    scint
        .manifest
        .parameters
        .iter()
        .filter_map(|(k, &w)| Some((k.strip_prefix("mass_fraction_z")?.parse().ok()?, w)))
        .collect()
}

/// Half-width of the crystal cross-section \[mm\]; matches the 3x3 mm reference geometry.
/// TODO: plumb the real x/y size from the geometry stage.
pub const DEFAULT_LATERAL_HALF_MM: f64 = 1.5;

/// Rotates unit vector `d` by polar angle (cos_t) and azimuth `phi` about itself.
fn rotate_direction(d: [f64; 3], cos_t: f64, phi: f64) -> [f64; 3] {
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

fn axis_exit_mm(p: f64, d: f64, lo: f64, hi: f64) -> f64 {
    if d > 1e-12 {
        (hi - p) / d
    } else if d < -1e-12 {
        (lo - p) / d
    } else {
        f64::INFINITY
    }
}

/// Crystal shape for the photon walk. The beam runs along +z on the axis x = y = 0. Box and
/// cylinder span z in [0, L] around that axis; a convex polyhedron keeps its own (STL) coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum CrystalShape {
    Box {
        half_x_mm: f64,
        half_y_mm: f64,
    },
    Cylinder {
        radius_mm: f64,
    },
    /// Intersection of half-spaces n·p ≤ d (`[nx, ny, nz, d]`, unit outward n, mm), plus the area of
    /// the readout face (the face with outward normal +z at the largest z).
    Polyhedron {
        planes: Vec<[f64; 4]>,
        readout_area_mm2: f64,
    },
}

fn sub3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

impl CrystalShape {
    /// Builds from the geometry artifact fields (`x_mm`/`y_mm` are full widths).
    pub fn from_dims(kind: &str, x_mm: f64, y_mm: f64, r_mm: f64) -> Self {
        if kind == "cylinder" {
            CrystalShape::Cylinder {
                radius_mm: r_mm.max(1e-3),
            }
        } else {
            CrystalShape::Box {
                half_x_mm: (0.5 * x_mm).max(1e-3),
                half_y_mm: (0.5 * y_mm).max(1e-3),
            }
        }
    }

    /// Convex polyhedron from a closed triangle mesh (any winding). Errors if the mesh is empty,
    /// degenerate or not convex (a vertex outside one of the face planes).
    pub fn convex_from_triangles(tris: &[[[f64; 3]; 3]]) -> Result<Self, String> {
        let verts: Vec<[f64; 3]> = tris.iter().flatten().copied().collect();
        if verts.is_empty() {
            return Err("empty mesh".into());
        }
        let n = verts.len() as f64;
        let c = [0, 1, 2].map(|k| verts.iter().map(|v| v[k]).sum::<f64>() / n);
        let scale = verts
            .iter()
            .map(|v| dot3(sub3(*v, c), sub3(*v, c)).sqrt())
            .fold(0.0, f64::max)
            .max(1e-9);
        let tol = 1e-6 * scale;
        let mut planes: Vec<[f64; 4]> = Vec::new();
        let mut face_area: Vec<f64> = Vec::new();
        for t in tris {
            let raw = cross3(sub3(t[1], t[0]), sub3(t[2], t[0]));
            let len = dot3(raw, raw).sqrt();
            if len < 1e-12 * scale * scale {
                continue; // degenerate triangle
            }
            let mut nrm = raw.map(|x| x / len);
            if dot3(nrm, sub3(c, t[0])) > 0.0 {
                nrm = nrm.map(|x| -x); // orient outwards
            }
            let d = dot3(nrm, t[0]);
            match planes
                .iter()
                .position(|p| dot3([p[0], p[1], p[2]], nrm) > 1.0 - 1e-9 && (p[3] - d).abs() < tol)
            {
                Some(i) => face_area[i] += 0.5 * len,
                None => {
                    planes.push([nrm[0], nrm[1], nrm[2], d]);
                    face_area.push(0.5 * len);
                }
            }
        }
        if planes.len() < 4 {
            return Err("mesh has fewer than four distinct faces".into());
        }
        for p in &planes {
            if verts
                .iter()
                .any(|v| dot3([p[0], p[1], p[2]], *v) - p[3] > tol)
            {
                return Err("mesh is not convex".into());
            }
        }
        let z_max = verts.iter().map(|v| v[2]).fold(f64::MIN, f64::max);
        let readout_area_mm2 = planes
            .iter()
            .zip(&face_area)
            .filter(|(p, _)| p[2] > 1.0 - 1e-6 && (p[3] - z_max).abs() < tol)
            .map(|(_, a)| *a)
            .sum();
        Ok(CrystalShape::Polyhedron {
            planes,
            readout_area_mm2,
        })
    }

    /// Entry and exit z of the beam axis (x = y = 0, +z); None if the beam misses the crystal.
    pub fn axis_chord_mm(&self, l: f64) -> Option<(f64, f64)> {
        match self {
            CrystalShape::Polyhedron { planes, .. } => {
                let (mut z_in, mut z_out) = (f64::NEG_INFINITY, f64::INFINITY);
                for p in planes {
                    if p[2].abs() < 1e-12 {
                        if p[3] < 0.0 {
                            return None; // the axis lies outside this side plane
                        }
                    } else if p[2] > 0.0 {
                        z_out = z_out.min(p[3] / p[2]);
                    } else {
                        z_in = z_in.max(p[3] / p[2]);
                    }
                }
                (z_out > z_in && z_in.is_finite() && z_out.is_finite()).then_some((z_in, z_out))
            }
            _ => Some((0.0, l.max(1e-2))),
        }
    }

    /// Entry and exit distance of the ray `p + t d` (t ≥ 0) through the crystal; None if it misses.
    pub fn ray_chord_mm(&self, p: [f64; 3], d: [f64; 3], l: f64) -> Option<(f64, f64)> {
        let (mut t0, mut t1) = (0.0f64, f64::INFINITY);
        let mut slab = |n: [f64; 3], off: f64| -> bool {
            let den = dot3(n, d);
            let num = off - dot3(n, p);
            if den.abs() < 1e-12 {
                return num >= 0.0;
            }
            let t = num / den;
            if den > 0.0 {
                t1 = t1.min(t);
            } else {
                t0 = t0.max(t);
            }
            true
        };
        let l = l.max(1e-2);
        let ok = match self {
            CrystalShape::Box {
                half_x_mm,
                half_y_mm,
            } => [
                ([1.0, 0.0, 0.0], *half_x_mm),
                ([-1.0, 0.0, 0.0], *half_x_mm),
                ([0.0, 1.0, 0.0], *half_y_mm),
                ([0.0, -1.0, 0.0], *half_y_mm),
                ([0.0, 0.0, 1.0], l),
                ([0.0, 0.0, -1.0], 0.0),
            ]
            .into_iter()
            .all(|(n, o)| slab(n, o)),
            CrystalShape::Polyhedron { planes, .. } => {
                planes.iter().all(|q| slab([q[0], q[1], q[2]], q[3]))
            }
            CrystalShape::Cylinder { radius_mm } => {
                if !(slab([0.0, 0.0, 1.0], l) && slab([0.0, 0.0, -1.0], 0.0)) {
                    false
                } else {
                    let a = d[0] * d[0] + d[1] * d[1];
                    let b = p[0] * d[0] + p[1] * d[1];
                    let c = p[0] * p[0] + p[1] * p[1] - radius_mm * radius_mm;
                    if a < 1e-12 {
                        c <= 0.0
                    } else {
                        let disc = b * b - a * c;
                        if disc < 0.0 {
                            false
                        } else {
                            t0 = t0.max((-b - disc.sqrt()) / a);
                            t1 = t1.min((-b + disc.sqrt()) / a);
                            true
                        }
                    }
                }
            }
        };
        (ok && t1 > t0).then_some((t0, t1))
    }

    /// Distance along `dir` from `pos` to the crystal surface [mm].
    pub fn exit_distance_mm(&self, pos: [f64; 3], dir: [f64; 3], l: f64) -> f64 {
        if let CrystalShape::Polyhedron { planes, .. } = self {
            return planes
                .iter()
                .filter_map(|p| {
                    let den = p[0] * dir[0] + p[1] * dir[1] + p[2] * dir[2];
                    (den > 1e-12).then(|| (p[3] - dot3([p[0], p[1], p[2]], pos)) / den)
                })
                .fold(f64::INFINITY, f64::min)
                .max(0.0);
        }
        let lateral = match *self {
            CrystalShape::Box {
                half_x_mm,
                half_y_mm,
            } => axis_exit_mm(pos[0], dir[0], -half_x_mm, half_x_mm)
                .min(axis_exit_mm(pos[1], dir[1], -half_y_mm, half_y_mm)),
            CrystalShape::Cylinder { radius_mm } => {
                let a = dir[0] * dir[0] + dir[1] * dir[1];
                if a < 1e-12 {
                    f64::INFINITY
                } else {
                    let b = pos[0] * dir[0] + pos[1] * dir[1];
                    let c = pos[0] * pos[0] + pos[1] * pos[1] - radius_mm * radius_mm;
                    let disc = (b * b - a * c).max(0.0);
                    (-b + disc.sqrt()) / a
                }
            }
            CrystalShape::Polyhedron { .. } => unreachable!(),
        };
        lateral.min(axis_exit_mm(pos[2], dir[2], 0.0, l)).max(0.0)
    }
}
/// Sample a path length in [0, len] from an exponential with rate `mu` (truncated).
fn sample_trunc_exp(rng: &mut Rng, mu: f64, len: f64) -> f64 {
    let u = rng.next_f64();
    if mu * len < 1e-9 {
        u * len
    } else {
        -(1.0 - u * (1.0 - (-mu * len).exp())).ln() / mu
    }
}

/// Tabulated-cross-section transport (Geant4-effective mu_pe / mu_compton) with a
/// photon walk in a 3D box (pencil beam on axis along z). Returns None if tables are missing.
fn lod0_transport_tabulated(
    source: &SourceModel,
    n_primaries: usize,
    thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    seed: u64,
) -> Option<TransportArtifact> {
    let pe_tab = scint.curves.get("mu_pe_per_cm")?;
    let co_tab = scint.curves.get("mu_compton_per_cm")?;
    // optional: without a Rayleigh table the walk has photoelectric + Compton only
    let ra_tab = scint.curves.get("mu_rayleigh_per_cm");
    // the angular model needs the composition; without it Rayleigh is left out
    let rayleigh = ra_tab.and_then(|_| RayleighSampler::new(&mass_fractions(scint)));
    let ra_tab = ra_tab.filter(|_| rayleigh.is_some());
    let mu_at = |e: f64| {
        (
            pe_tab.eval_loglog_clamped(e),
            co_tab.eval_loglog_clamped(e),
            ra_tab.map_or(0.0, |t| t.eval_loglog_clamped(e)),
        )
    };
    let energy_kev = source.lines[0].0;
    let mono_pencil = source.is_mono_pencil();
    let (mu_pe0, mu_co0, mu_ra0) = mu_at(energy_kev);
    let mu_tot = mu_pe0 + mu_co0 + mu_ra0;
    // beam chord through the crystal; a polyhedron the beam misses gives no interactions
    let (z_in, z_out) = shape.axis_chord_mm(thickness_mm).unwrap_or((0.0, 0.0));
    let l_mm = z_out - z_in;
    let interact_prob = if l_mm > 0.0 {
        (1.0 - (-mu_tot * l_mm / 10.0).exp()).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let l_box = thickness_mm.max(1e-2);

    let n_blocks = n_primaries.div_ceil(RNG_BLOCK);
    let blocks: Vec<Vec<TransportEvent>> = {
        use rayon::prelude::*;
        (0..n_blocks)
            .into_par_iter()
            .map(|b| {
                let start = b * RNG_BLOCK;
                let end = (start + RNG_BLOCK).min(n_primaries);
                let mut rng = Rng::stream(seed, b as u64);
                let mut local = Vec::with_capacity(end - start);
                for event_id in start..end {
                    let (mut pos, mut dir, mut e_cur);
                    if mono_pencil {
                        // unchanged fast path (bit-identical to the pencil-only walk)
                        if rng.next_f64() > interact_prob {
                            continue;
                        }
                        pos = [
                            0.0,
                            0.0,
                            z_in + sample_trunc_exp(&mut rng, mu_tot / 10.0, l_mm),
                        ];
                        dir = [0.0, 0.0, 1.0];
                        e_cur = energy_kev;
                    } else {
                        let (p0, d0, e) = source.sample(&mut rng, z_in);
                        let Some((t_in, t_out)) = shape.ray_chord_mm(p0, d0, l_box) else {
                            continue;
                        };
                        let (a, b_c, c) = mu_at(e);
                        let mt = (a + b_c + c) / 10.0;
                        let chord = t_out - t_in;
                        if rng.next_f64() > 1.0 - (-mt * chord).exp() {
                            continue;
                        }
                        let t = t_in + sample_trunc_exp(&mut rng, mt, chord);
                        pos = [0, 1, 2].map(|k| p0[k] + t * d0[k]);
                        dir = d0;
                        e_cur = e;
                    }
                    let mut edep = 0.0;
                    let mut label = "compton";
                    for step in 0..MAX_COMPTON_CHAIN {
                        let (p, c, r) = if step == 0 && mono_pencil {
                            (mu_pe0, mu_co0, mu_ra0)
                        } else {
                            mu_at(e_cur)
                        };
                        let m = p + c + r;
                        if step > 0 {
                            let d_exit = shape.exit_distance_mm(pos, dir, l_box);
                            let mu_mm = m / 10.0;
                            if rng.next_f64() >= 1.0 - (-mu_mm * d_exit).exp() {
                                break; // escapes
                            }
                            let s = sample_trunc_exp(&mut rng, mu_mm, d_exit);
                            for (x, d) in pos.iter_mut().zip(dir.iter()) {
                                *x += s * d;
                            }
                        }
                        let pick = rng.next_f64() * m;
                        if pick < p {
                            edep += e_cur;
                            if step == 0 {
                                label = "photoelectric";
                            }
                            break;
                        }
                        if pick >= p + c {
                            // Rayleigh: new direction, no energy loss
                            if step == 0 {
                                label = "rayleigh";
                            }
                            let cos_t = rayleigh
                                .as_ref()
                                .map_or(1.0, |r| r.sample_cos(&mut rng, e_cur));
                            let phi = std::f64::consts::TAU * rng.next_f64();
                            dir = rotate_direction(dir, cos_t, phi);
                            continue;
                        }
                        let d = sample_compton_edep_kev(&mut rng, e_cur);
                        edep += d;
                        let e_new = e_cur - d;
                        if e_new <= 1.0 {
                            break;
                        }
                        let cos_t = (1.0 + 511.0 * (1.0 / e_cur - 1.0 / e_new)).clamp(-1.0, 1.0);
                        let phi = std::f64::consts::TAU * rng.next_f64();
                        dir = rotate_direction(dir, cos_t, phi);
                        e_cur = e_new;
                    }
                    // Rayleigh-only histories leave no deposit (Geant4 counts deposits, not interactions)
                    if edep > 0.0 {
                        local.push(TransportEvent {
                            event_id,
                            edep_kev: edep,
                            interaction: label.to_string(),
                        });
                    }
                }
                local
            })
            .collect()
    };
    let total_events: usize = blocks.iter().map(Vec::len).sum();
    let mut events = Vec::with_capacity(total_events);
    for b in blocks {
        events.extend(b);
    }

    Some(TransportArtifact {
        engine: "lod0-rust-analytic-mc".to_string(),
        source_energy_kev: source.max_energy_kev(),
        geometric_efficiency: source.geometric_efficiency(),
        crystal_thickness_mm: if matches!(shape, CrystalShape::Polyhedron { .. }) {
            l_mm
        } else {
            thickness_mm
        },
        interacting_events: events.len(),
        total_primaries: n_primaries,
        isotope: None,
        events,
    })
}

/// Geometric light-coupling factor: sensor active area over crystal readout-face area, capped at 1.
/// First-order bound: ignores reflectors, grease and light-guide effects.
pub fn coupling_area_factor(shape: &CrystalShape, sensor_side_mm: f64) -> f64 {
    let face = match *shape {
        CrystalShape::Box {
            half_x_mm,
            half_y_mm,
        } => 4.0 * half_x_mm * half_y_mm,
        CrystalShape::Cylinder { radius_mm } => std::f64::consts::PI * radius_mm * radius_mm,
        CrystalShape::Polyhedron {
            readout_area_mm2, ..
        } => readout_area_mm2,
    };
    let sensor = sensor_side_mm.max(0.0) * sensor_side_mm.max(0.0);
    if face <= 0.0 {
        1.0
    } else {
        (sensor / face).clamp(0.0, 1.0)
    }
}

pub fn run_lod0_transport_shaped(
    energy_kev: f64,
    n_primaries: usize,
    thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    seed: u64,
) -> TransportArtifact {
    run_lod0_transport_source(
        &SourceModel::mono_pencil(energy_kev),
        n_primaries,
        thickness_mm,
        shape,
        scint,
        seed,
    )
}

/// Transport for any source model. Without cross-section tables only the legacy power-law
/// model (pencil beam, highest line) is available.
pub fn run_lod0_transport_source(
    source: &SourceModel,
    n_primaries: usize,
    thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    seed: u64,
) -> TransportArtifact {
    lod0_transport_tabulated(source, n_primaries, thickness_mm, shape, scint, seed).unwrap_or_else(
        || {
            run_lod0_transport_powerlaw(
                source.max_energy_kev(),
                n_primaries,
                thickness_mm,
                scint,
                seed,
            )
        },
    )
}

/// Default 3x3 mm box (the Geant4 reference geometry).
pub fn run_lod0_transport(
    energy_kev: f64,
    n_primaries: usize,
    thickness_mm: f64,
    scint: &LoadedComponent,
    seed: u64,
) -> TransportArtifact {
    let shape = CrystalShape::Box {
        half_x_mm: DEFAULT_LATERAL_HALF_MM,
        half_y_mm: DEFAULT_LATERAL_HALF_MM,
    };
    run_lod0_transport_shaped(energy_kev, n_primaries, thickness_mm, shape, scint, seed)
}
/// Legacy power-law model, used only when the cross-section tables are absent.
fn run_lod0_transport_powerlaw(
    energy_kev: f64,
    n_primaries: usize,
    thickness_mm: f64,
    scint: &LoadedComponent,
    seed: u64,
) -> TransportArtifact {
    let mut rng = Rng::new(seed);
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

    // Approximate energy scaling of total attenuation and photoelectric fraction
    let e_ratio = (511.0 / energy_kev.max(20.0)).clamp(0.1, 15.0);
    let mu_eff = mu_511_per_cm * e_ratio.powf(0.65);
    let thickness_cm = (thickness_mm / 10.0).max(0.05);
    let interact_prob = (1.0 - (-mu_eff * thickness_cm).exp()).clamp(0.01, 0.999);
    let pe_prob = (pe_frac_511 * e_ratio.powf(1.2)).clamp(0.02, 0.92);

    let mut events = Vec::with_capacity(n_primaries);
    for event_id in 0..n_primaries {
        if rng.next_f64() > interact_prob {
            continue;
        }
        let (edep_kev, interaction) = if rng.next_f64() < pe_prob {
            (energy_kev, "photoelectric".to_string())
        } else {
            (
                sample_compton_edep_kev(&mut rng, energy_kev),
                "compton".to_string(),
            )
        };
        events.push(TransportEvent {
            event_id,
            edep_kev,
            interaction,
        });
    }

    TransportArtifact {
        engine: "lod0-rust-analytic-mc".to_string(),
        source_energy_kev: energy_kev,
        crystal_thickness_mm: thickness_mm,
        interacting_events: events.len(),
        total_primaries: n_primaries,
        isotope: None,
        events,
        geometric_efficiency: 1.0,
    }
}

/// Runs LOD-0 transport for either a multi-line radioisotope, a cosmic muon MIP source,
/// or a standard monoenergetic beam.
#[allow(clippy::too_many_arguments)]
pub fn run_lod0_source_transport(
    particle: &str,
    energy_kev: f64,
    isotope_opt: Option<&str>,
    n_primaries: usize,
    thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    seed: u64,
) -> TransportArtifact {
    let iso_spec = isotope_opt.and_then(lookup_isotope);
    let is_muon = particle.trim().eq_ignore_ascii_case("mu-")
        || particle.trim().eq_ignore_ascii_case("mu+")
        || iso_spec.is_some_and(|s| s.id.eq_ignore_ascii_case("Cosmic-Muon"));

    if is_muon {
        let mut rng = Rng::new(seed ^ 0x4D55_3030);
        let density_g_cm3 = scint
            .manifest
            .parameters
            .get("density_g_cm3")
            .copied()
            .unwrap_or_else(|| {
                if scint.manifest.id.contains("lyso") {
                    7.10
                } else {
                    1.023
                }
            });
        // Minimum ionizing particle dE/dx ~ 1.65 MeV cm^2/g for high-Z crystals, ~1.95 for plastic
        let mip_mev_cm2_g = if density_g_cm3 > 4.0 { 1.48 } else { 1.95 };
        let thickness_cm = (thickness_mm / 10.0).max(0.05);
        let nominal_mip_kev = mip_mev_cm2_g * density_g_cm3 * thickness_cm * 1000.0;
        let mut events = Vec::with_capacity(n_primaries);
        for event_id in 0..n_primaries {
            // Sea-level cosmic muon cos^2(theta) zenith distribution capped to crystal acceptance
            let cos_th = (0.65 + 0.35 * rng.next_f64()).clamp(0.5, 1.0);
            let mean_kev = nominal_mip_kev / cos_th;
            let edep_kev = rng.next_gamma(12.0, mean_kev / 12.0);
            events.push(TransportEvent {
                event_id,
                edep_kev,
                interaction: "mip-ionization".to_string(),
            });
        }
        return TransportArtifact {
            engine: "lod0-rust-analytic-mc".to_string(),
            source_energy_kev: nominal_mip_kev,
            crystal_thickness_mm: thickness_mm,
            interacting_events: events.len(),
            total_primaries: n_primaries,
            isotope: Some("Cosmic-Muon".to_string()),
            geometric_efficiency: 1.0,
            events,
        };
    }

    if let Some(spec) = iso_spec {
        if !spec.lines.is_empty() {
            let total_w: f64 = spec.lines.iter().map(|l| l.intensity).sum();
            let mut merged = Vec::new();
            let mut allocated = 0usize;
            for (idx, line) in spec.lines.iter().enumerate() {
                let count = if idx + 1 == spec.lines.len() {
                    n_primaries.saturating_sub(allocated)
                } else {
                    ((n_primaries as f64) * (line.intensity / total_w)).round() as usize
                };
                allocated += count;
                if count == 0 {
                    continue;
                }
                let sub = run_lod0_transport_shaped(
                    line.energy_kev,
                    count,
                    thickness_mm,
                    shape.clone(),
                    scint,
                    seed.wrapping_add((idx as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15)),
                );
                for mut ev in sub.events {
                    ev.event_id = merged.len();
                    merged.push(ev);
                }
            }
            return TransportArtifact {
                engine: "lod0-rust-analytic-mc".to_string(),
                source_energy_kev: spec.primary_energy_kev,
                crystal_thickness_mm: thickness_mm,
                interacting_events: merged.len(),
                total_primaries: n_primaries,
                isotope: Some(spec.id.to_string()),
                geometric_efficiency: 1.0,
                events: merged,
            };
        }
    }

    run_lod0_transport_shaped(energy_kev, n_primaries, thickness_mm, shape, scint, seed)
}

fn sample_binomial_u64(rng: &mut Rng, n: usize, p: f64) -> usize {
    if n == 0 || p <= 0.0 {
        return 0;
    }
    if p >= 1.0 {
        return n;
    }
    if n <= 50_000 {
        let mut k = 0usize;
        for _ in 0..n {
            if rng.next_f64() < p {
                k += 1;
            }
        }
        k
    } else {
        let mean = (n as f64) * p;
        let sigma = (mean * (1.0 - p)).sqrt();
        let draw = rng.next_normal(mean, sigma);
        draw.round().clamp(0.0, n as f64) as usize
    }
}

/// Source-aware LOD-0 transport with optional narrow-beam Beer-Lambert / XCOM shielding stack.
///
/// Each incident photon line of energy E survives the absorber/collimator stack with
/// probability `stack_transmission(shielding_layers, E, face_area_mm2)`. Total primaries
/// remain `events`, so detected efficiency directly reflects shield attenuation.
#[allow(clippy::too_many_arguments)]
pub fn run_lod0_source_transport_shielded(
    particle: &str,
    energy_kev: f64,
    isotope: Option<&str>,
    events: usize,
    crystal_thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    shielding_layers: &[ShieldLayer],
    face_area_mm2: f64,
    seed: u64,
) -> TransportArtifact {
    if shielding_layers.is_empty() {
        return run_lod0_source_transport(
            particle,
            energy_kev,
            isotope,
            events,
            crystal_thickness_mm,
            shape,
            scint,
            seed,
        );
    }

    let iso = isotope.and_then(lookup_isotope);
    let is_muon = iso.is_some_and(|s| s.id.eq_ignore_ascii_case("Cosmic-Muon"));
    let photon = !is_muon
        && iso
            .map(|s| shielding::is_photon(s.particle))
            .unwrap_or(shielding::is_photon(particle));
    if !photon {
        return run_lod0_source_transport(
            particle,
            energy_kev,
            isotope,
            events,
            crystal_thickness_mm,
            shape,
            scint,
            seed,
        );
    }

    let mut rng = Rng::new(seed ^ 0x51A1_ED01);
    if let Some(spec) = iso {
        if spec.lines.len() > 1 {
            let total_w: f64 = spec.lines.iter().map(|l| l.intensity).sum();
            let mut merged = Vec::new();
            let mut allocated = 0usize;
            for (idx, line) in spec.lines.iter().enumerate() {
                let n_line = if idx + 1 == spec.lines.len() {
                    events.saturating_sub(allocated)
                } else {
                    ((events as f64) * (line.intensity / total_w)).round() as usize
                };
                allocated += n_line;
                let t_line = stack_transmission(shielding_layers, line.energy_kev, face_area_mm2);
                let n_tx = sample_binomial_u64(&mut rng, n_line, t_line);
                if n_tx == 0 {
                    continue;
                }
                let sub = run_lod0_source_transport(
                    spec.particle,
                    line.energy_kev,
                    None,
                    n_tx,
                    crystal_thickness_mm,
                    shape.clone(),
                    scint,
                    seed.wrapping_add((idx as u64 + 1) * 7919),
                );
                for mut ev in sub.events {
                    ev.event_id = merged.len();
                    merged.push(ev);
                }
            }
            return TransportArtifact {
                engine: "lod0-rust-analytic-mc".to_string(),
                source_energy_kev: spec.primary_energy_kev,
                crystal_thickness_mm,
                interacting_events: merged.len(),
                total_primaries: events,
                isotope: Some(spec.id.to_string()),
                geometric_efficiency: 1.0,
                events: merged,
            };
        }
    }

    let e_ref = iso.map(|s| s.primary_energy_kev).unwrap_or(energy_kev);
    let t_stack = stack_transmission(shielding_layers, e_ref, face_area_mm2);
    let n_tx = sample_binomial_u64(&mut rng, events, t_stack);
    let mut art = if n_tx == 0 {
        TransportArtifact {
            engine: "lod0-rust-analytic-mc".to_string(),
            source_energy_kev: e_ref,
            crystal_thickness_mm,
            interacting_events: 0,
            total_primaries: events,
            isotope: isotope.map(str::to_string),
            geometric_efficiency: 1.0,
            events: Vec::new(),
        }
    } else {
        run_lod0_source_transport(
            particle,
            e_ref,
            isotope,
            n_tx,
            crystal_thickness_mm,
            shape,
            scint,
            seed,
        )
    };
    art.total_primaries = events;
    art
}

/// Runs LOD-0 transport for a weighted multi-isotope mixture (e.g. `Cs-137 + Co-60` or
/// `Na-22 + Am-241`) with optional narrow-beam Beer-Lambert shielding. Falls back to
/// single-source `run_lod0_source_transport_shielded` when `isotope_mix` is empty.
#[allow(clippy::too_many_arguments)]
pub fn run_lod0_source_transport_mixed(
    particle: &str,
    energy_kev: f64,
    isotope: Option<&str>,
    isotope_mix: &[IsotopeMixEntry],
    events: usize,
    crystal_thickness_mm: f64,
    shape: CrystalShape,
    scint: &LoadedComponent,
    shielding_layers: &[ShieldLayer],
    face_area_mm2: f64,
    seed: u64,
) -> TransportArtifact {
    let active: Vec<(&IsotopeSpec, f64)> = isotope_mix
        .iter()
        .filter(|e| e.weight.is_finite() && e.weight > 0.0)
        .filter_map(|e| lookup_isotope(&e.isotope).map(|s| (s, e.weight)))
        .collect();
    if active.is_empty() {
        return run_lod0_source_transport_shielded(
            particle,
            energy_kev,
            isotope,
            events,
            crystal_thickness_mm,
            shape,
            scint,
            shielding_layers,
            face_area_mm2,
            seed,
        );
    }

    let total_w: f64 = active.iter().map(|(_, w)| *w).sum();
    let mut merged = Vec::new();
    let mut allocated = 0usize;
    let mut max_primary_kev = 0.0_f64;
    let mut labels = Vec::with_capacity(active.len());

    for (idx, &(spec, w)) in active.iter().enumerate() {
        labels.push(spec.id);
        max_primary_kev = max_primary_kev.max(spec.primary_energy_kev);
        let n_comp = if idx + 1 == active.len() {
            events.saturating_sub(allocated)
        } else {
            ((events as f64) * (w / total_w)).round() as usize
        };
        allocated += n_comp;
        if n_comp == 0 {
            continue;
        }
        let sub = run_lod0_source_transport_shielded(
            spec.particle,
            spec.primary_energy_kev,
            Some(spec.id),
            n_comp,
            crystal_thickness_mm,
            shape.clone(),
            scint,
            shielding_layers,
            face_area_mm2,
            seed.wrapping_add((idx as u64 + 1).wrapping_mul(0x517C_C1B7_2722_0A95)),
        );
        for mut ev in sub.events {
            ev.event_id = merged.len();
            merged.push(ev);
        }
    }

    TransportArtifact {
        engine: "lod0-rust-analytic-mc".to_string(),
        source_energy_kev: max_primary_kev.max(1.0),
        crystal_thickness_mm,
        interacting_events: merged.len(),
        total_primaries: events,
        isotope: Some(labels.join("+")),
        geometric_efficiency: 1.0,
        events: merged,
    }
}

/// SiPM dark-count temperature factor for an EC-fitted coefficient `alpha` [1/K]:
/// exp(alpha·(T − 293.15 K)). Same model as [`dcr_temperature_factor`] (doubling temperature
/// ln2/alpha, reference [`FLEXRAY_DCR_REFERENCE_K`]); FleX-RAY S13360-3075CS fit: alpha = 0.0525 1/K
/// (Zenodo 10639136, CC-BY-4.0, −21..+25 °C, R² = 0.9948).
pub fn sipm_dcr_temp_scale(temperature_k: f64, temp_coeff_per_k: f64) -> f64 {
    let alpha = temp_coeff_per_k.clamp(0.0, 0.25);
    if alpha <= 0.0 {
        return 1.0;
    }
    dcr_temperature_factor(
        temperature_k.clamp(70.0, 420.0),
        FLEXRAY_DCR_REFERENCE_K,
        std::f64::consts::LN_2 / alpha,
    )
}

/// Calibrated power-law PMT dynode gain scaling: (|V_HV| / V_0)^beta.
/// Default `beta = 8.1063` at `V_0 = 1000 V` is calibrated against the real NNVT N2014
/// 10-stage dynode PMT EC dataset (Zenodo 23512976, CC-BY-4.0, 780..980 V).
pub fn pmt_hv_gain_scale(bias_v: f64, nominal_hv_v: f64, hv_exponent: f64) -> f64 {
    let v = bias_v.abs();
    if v < 100.0 || nominal_hv_v <= 0.0 {
        return 1.0;
    }
    (v / nominal_hv_v).powf(hv_exponent.clamp(1.0, 15.0))
}

/// Optional EC-calibrated sensor parameter overrides applied from a calibration fit.
#[derive(Debug, Clone, Copy, Default)]
pub struct SensorCalibOverride {
    pub dcr_kcps: Option<f64>,
    pub dcr_temp_coeff_per_k: Option<f64>,
    pub pmt_gain_at_v0_1e6: Option<f64>,
    pub pmt_hv_exponent: Option<f64>,
    pub pmt_tts_sigma_ns: Option<f64>,
    pub pmt_dcr_hz: Option<f64>,
}

#[allow(clippy::too_many_arguments)]
pub fn run_sensor_response(
    transport: &TransportArtifact,
    scint: &LoadedComponent,
    sensor: &LoadedComponent,
    collection_eff: f64,
    bias_v: f64,
    temperature_k: f64,
    calib: SensorCalibOverride,
    seed: u64,
) -> SensorArtifact {
    let light_yield_per_mev = scint
        .manifest
        .parameters
        .get("light_yield_ph_per_mev")
        .copied()
        .unwrap_or(32_000.0);
    let intrinsic_res_sigma = scint
        .manifest
        .parameters
        .get("intrinsic_resolution_sigma")
        .copied()
        .unwrap_or(0.035);
    let tau_scint_ns = scint
        .manifest
        .parameters
        .get("decay_time_ns")
        .copied()
        .unwrap_or(40.0);

    // Compute exact spectral overlap between scintillator emission and vendor PDE/QE table
    let response_curve = sensor
        .curves
        .get("pde_vs_wavelength")
        .or_else(|| sensor.curves.get("qe_vs_wavelength"));
    let effective_qe_or_pde = match (scint.curves.get("emission_spectrum"), response_curve) {
        (Some(em), Some(resp)) => TabulatedCurve::spectral_weighted_average(em, resp),
        _ => sensor
            .manifest
            .parameters
            .get("peak_pde_or_qe")
            .copied()
            .unwrap_or(0.35),
    }
    .clamp(0.01, 0.99);

    let gain = sensor
        .manifest
        .parameters
        .get("gain")
        .copied()
        .unwrap_or(1.7e6);
    let gain_spread = sensor
        .manifest
        .parameters
        .get("gain_spread_sigma")
        .copied()
        .unwrap_or(0.10);
    let tau_rise_ns = sensor
        .manifest
        .parameters
        .get("tau_rise_ns")
        .copied()
        .unwrap_or(2.0);
    let tau_sensor_fall_ns = sensor
        .manifest
        .parameters
        .get("tau_fall_ns")
        .copied()
        .unwrap_or(35.0);
    let tau_fall_ns =
        (tau_scint_ns * tau_scint_ns + tau_sensor_fall_ns * tau_sensor_fall_ns).sqrt();

    let is_sipm = sensor.manifest.category == ComponentCategory::Sipm;
    let num_cells = sensor
        .manifest
        .parameters
        .get("num_microcells")
        .copied()
        .unwrap_or(3_600.0)
        .max(64.0);
    let crosstalk_prob = sensor
        .manifest
        .parameters
        .get("crosstalk_prob")
        .copied()
        .unwrap_or(0.07)
        .clamp(0.0, 0.75);

    // Bias dependence: SiPM scales with V_ov; PMT scales with (|V_HV| / V_0)^beta (N2014 EC calibrated).
    let bp = |k: &str, d: f64| sensor.manifest.parameters.get(k).copied().unwrap_or(d);
    // Temperature: V_br shifts linearly (so the overvoltage at fixed bias changes), DCR grows
    // exponentially. Without the optional parameters the model is temperature independent.
    let t_ref = bp("reference_temperature_k", 298.15);
    let v_br = match bp("breakdown_v", 0.0) {
        v if v > 0.0 => breakdown_at_temperature(
            v,
            bp("breakdown_temp_coeff_mv_per_k", 0.0),
            temperature_k,
            t_ref,
        ),
        v => v,
    };
    // An EC-fitted exponential coefficient alpha [1/K] (DCR ~ exp(alpha T)) is the same model
    // with doubling temperature ln2 / alpha. The FleX-RAY fit (#3) gives DCR at 293.15 K, so
    // that is the reference temperature of a calibrated DCR.
    let (dcr_t_ref, dcr_doubling_k) = match calib.dcr_temp_coeff_per_k {
        Some(a) if a > 0.0 => (FLEXRAY_DCR_REFERENCE_K, std::f64::consts::LN_2 / a),
        _ => (t_ref, bp("dcr_doubling_temperature_k", 0.0)),
    };
    let dcr_factor = dcr_temperature_factor(temperature_k, dcr_t_ref, dcr_doubling_k);
    let is_pmt = sensor.manifest.category == ComponentCategory::Pmt;
    let scale = if is_sipm && v_br > 0.0 {
        sipm_bias_scaling(
            bias_v,
            v_br,
            bp("nominal_overvoltage_v", 2.7),
            bp("pde_saturation_voltage_v", 3.0),
        )
    } else {
        BiasScaling {
            gain: 1.0,
            crosstalk: 1.0,
            pde: 1.0,
        }
    };
    let gain = if is_pmt {
        let base_g = calib
            .pmt_gain_at_v0_1e6
            .map(|g1e6| g1e6.max(0.01) * 1e6)
            .unwrap_or(gain);
        let nominal_hv = sensor
            .manifest
            .parameters
            .get("nominal_hv_v")
            .copied()
            .unwrap_or(1000.0);
        let hv_exp = calib
            .pmt_hv_exponent
            .unwrap_or_else(|| bp("hv_exponent", 8.1063));
        if calib.pmt_gain_at_v0_1e6.is_some()
            || sensor.manifest.parameters.contains_key("nominal_hv_v")
        {
            base_g * pmt_hv_gain_scale(bias_v, nominal_hv, hv_exp)
        } else {
            base_g
        }
    } else {
        gain * scale.gain
    };
    let crosstalk_prob = (crosstalk_prob * scale.crosstalk).clamp(0.0, 0.75);
    let effective_qe_or_pde = (effective_qe_or_pde * scale.pde).clamp(0.0, 0.99);
    let tts_sigma_ns = if is_pmt {
        calib
            .pmt_tts_sigma_ns
            .unwrap_or_else(|| bp("tts_sigma_ns", 0.6654))
    } else {
        bp("sptr_sigma_ns", bp("tts_sigma_ns", 0.085))
    };

    // Dark counts and afterpulsing (SiPM only). Both rates scale ~ linearly with
    // overvoltage here, which is an unvalidated assumption.
    // EC calibration overrides (df-calib / main): `calib.dcr_kcps` replaces the datasheet DCR;
    // PMT DCR may be given in Hz (`calib.pmt_dcr_hz` or `dark_count_rate_hz`).
    let sipm_dcr_kcps = calib
        .dcr_kcps
        .unwrap_or_else(|| bp("dark_count_rate_kcps", 0.0));
    let pmt_dcr_kcps = calib
        .pmt_dcr_hz
        .or_else(|| {
            sensor
                .manifest
                .parameters
                .get("dark_count_rate_hz")
                .copied()
        })
        .map(|hz| hz.max(0.0) * 1e-3)
        .unwrap_or_else(|| bp("dark_count_rate_kcps", 0.0));
    let dcr_kcps = if is_sipm {
        sipm_dcr_kcps * scale.gain * dcr_factor
    } else if is_pmt {
        pmt_dcr_kcps * dcr_factor
    } else {
        0.0
    };
    let noise = if is_pmt {
        // PMT: dark counts and afterpulses are independent of the (unmodelled) HV dependence.
        let window_ns = bp("integration_window_ns", 5.0 * tau_fall_ns);
        SipmNoise {
            dark_mean: pmt_dcr_kcps * 1e3 * dcr_factor * window_ns * 1e-9,
            ap_prob: bp("afterpulse_prob", 0.0).clamp(0.0, 0.5),
            ap_weight: bp("afterpulse_charge_weight", 1.0).clamp(0.0, 10.0),
        }
    } else if is_sipm {
        let window_ns = bp("integration_window_ns", 5.0 * tau_fall_ns);
        SipmNoise {
            // same operation order as before the temperature model (bit-identical at factor 1)
            dark_mean: sipm_dcr_kcps * 1e3 * scale.gain * dcr_factor * window_ns * 1e-9,
            ap_prob: (bp("afterpulse_prob", 0.0) * scale.crosstalk).clamp(0.0, 0.5),
            ap_weight: bp("afterpulse_charge_weight", 0.5).clamp(0.0, 1.0),
        }
    } else {
        SipmNoise {
            dark_mean: 0.0,
            ap_prob: 0.0,
            ap_weight: 0.0,
        }
    };

    let model = SipmModel {
        n_cells: num_cells as u64,
        crosstalk: crosstalk_prob,
        q_single_c: gain * E_CHARGE,
        gain_spread,
    };
    let pmt = PmtModel::new(
        gain * E_CHARGE,
        bp("spe_resolution_sigma", gain_spread),
        bp("underamplified_fraction", 0.0),
        bp("underamplified_mean_frac", 0.2),
    );
    // Calibration knob: scales the detected photon yield (light yield × collection × PDE are
    // degenerate in a pulse-height spectrum, so a fit determines only their product).
    let light_yield_scale = bp("light_yield_scale", 1.0).max(0.0);
    let detection_prob =
        (collection_eff.clamp(0.01, 1.0) * effective_qe_or_pde * light_yield_scale).clamp(0.0, 1.0);

    let events: Vec<SensorPulseEvent> =
        map_blocks(&transport.events, seed ^ 0xA5A5_5A5A, |rng, ev| {
            let edep_mev = ev.edep_kev * 1e-3;
            let mean_ph = (edep_mev * light_yield_per_mev).max(0.0);
            // Include scintillator intrinsic non-proportionality broadening
            let intrinsic_factor = rng.next_normal(1.0, intrinsic_res_sigma).max(0.2);
            let n_photons = rng.next_poisson(mean_ph * intrinsic_factor);

            // Binomial thinning: each scintillation photon is detected independently.
            let n_pe = sample_binomial(rng, n_photons, detection_prob);

            let (n_fired_or_pe, charge_c) = if is_sipm {
                // Finite microcell saturation + Borel optical crosstalk + gain fluctuation
                sipm_charge_with_noise(rng, n_pe, &model, &noise)
            } else {
                // PMT: SPE Polya/Gamma peak + under-amplified tail, dark counts, afterpulses.
                // With all optional terms zero this draws exactly what the plain Gamma model drew.
                let n_dark = rng.next_poisson(noise.dark_mean);
                let n = n_pe + n_dark;
                let mut q = pmt.charge(rng, n);
                if noise.ap_prob > 0.0 {
                    let n_ap = sample_binomial(rng, n, noise.ap_prob);
                    q += n_ap as f64 * noise.ap_weight * pmt.q_main_c;
                }
                (n_pe, q)
            };

            SensorPulseEvent {
                event_id: ev.event_id,
                n_optical_photons: n_photons,
                n_fired_or_pe,
                total_charge_pc: charge_c * 1e12,
                tau_rise_ns,
                tau_fall_ns,
            }
        });

    let operating_point = SensorOperatingPoint {
        temperature_k,
        breakdown_v: (is_sipm && v_br > 0.0).then_some(v_br),
        overvoltage_v: (is_sipm && v_br > 0.0).then(|| (bias_v - v_br).max(0.0)),
        gain,
        crosstalk_prob: if is_sipm { crosstalk_prob } else { 0.0 },
        pde_effective: effective_qe_or_pde,
        dark_count_rate_kcps: dcr_kcps,
        afterpulse_prob: noise.ap_prob,
        dark_counts_per_event: noise.dark_mean,
        num_microcells: is_sipm.then_some(num_cells as u64),
        spe_peak_to_valley: if is_pmt { pmt.peak_to_valley() } else { None },
        underamplified_fraction: if is_pmt { pmt.f_under } else { 0.0 },
    };
    SensorArtifact {
        sensor_id: sensor.manifest.id.clone(),
        effective_qe_or_pde,
        operating_point: Some(operating_point),
        effective_gain: gain,
        tts_sigma_ns,
        events,
    }
}

/// Evaluates normalized bi-exponential pulse current i(t) \[A\] conserving total charge `q_c`.
pub fn bi_exp_current_a(t_s: f64, q_c: f64, tau_r_s: f64, tau_f_s: f64) -> f64 {
    if t_s <= 0.0 || q_c <= 0.0 {
        return 0.0;
    }
    let diff = (tau_f_s - tau_r_s).abs();
    if diff < 1e-12 * tau_f_s.max(tau_r_s) {
        let tau = 0.5 * (tau_r_s + tau_f_s);
        return q_c * (t_s / (tau * tau)) * (-t_s / tau).exp();
    }
    (q_c / (tau_f_s - tau_r_s)) * ((-t_s / tau_f_s).exp() - (-t_s / tau_r_s).exp())
}

/// LOD-0 behavioral TIA readout: single-pole transimpedance Rf/(1 + s tau), tau = 1/(2 pi BW),
/// and Johnson-Nyquist noise of Rf in the one-pole ENBW (pi/2) BW. The filter is integrated with an
/// exponential step and midpoint input on a fine step (min(tau, tau_rise)/50), which reproduces
/// the closed-form peak to < 0.1 % (benchmark q1); the waveform is reported on a 0.5 ns grid.
pub fn run_lod0_electronics(
    sensor: &SensorArtifact,
    feedback_r_ohm: f64,
    bandwidth_mhz: f64,
    temperature_k: f64,
    rail_mv: f64,
    seed: u64,
) -> ElectronicsArtifact {
    let mut rng = Rng::new(seed ^ 0x55AA_1234);
    let bw_hz = bandwidth_mhz.max(0.5) * 1e6;
    let enbw_hz = 0.5 * PI * bw_hz;
    let noise_rms_v =
        (4.0 * K_BOLTZMANN * temperature_k.max(4.0) * feedback_r_ohm * enbw_hz).sqrt();
    let noise_rms_mv = noise_rms_v * 1e3;

    // Single-pole TIA transfer peak factor computed numerically on a unit-charge reference pulse
    let ref_tr = sensor.events.first().map(|e| e.tau_rise_ns).unwrap_or(2.0) * 1e-9;
    let ref_tf = sensor.events.first().map(|e| e.tau_fall_ns).unwrap_or(50.0) * 1e-9;
    let dt_s = 0.5e-9_f64;
    let n_steps = ((6.0 * ref_tf) / dt_s).clamp(160.0, 1200.0) as usize;
    let tau_tia = 1.0 / (2.0 * PI * bw_hz);

    // Fine sub-steps per reporting step: exponential update with midpoint input (2nd order).
    let n_sub = ((dt_s / (tau_tia.min(ref_tr.max(1e-12)) / 50.0)).ceil() as usize).clamp(1, 4000);
    let h = dt_s / n_sub as f64;
    let decay = (-h / tau_tia).exp();

    let mut unit_v = 0.0_f64;
    let mut unit_peak_v_per_c = 0.0_f64;
    let mut sample_t_ns = Vec::with_capacity(n_steps);
    let mut sample_unit_i = Vec::with_capacity(n_steps);
    let mut sample_unit_v = Vec::with_capacity(n_steps);

    for step in 0..n_steps {
        let t_s = (step as f64) * dt_s;
        if step > 0 {
            for k in 0..n_sub {
                let tm = t_s - dt_s + (k as f64 + 0.5) * h;
                let v_ideal = bi_exp_current_a(tm, 1.0, ref_tr, ref_tf) * feedback_r_ohm;
                unit_v = v_ideal + (unit_v - v_ideal) * decay;
                unit_peak_v_per_c = unit_peak_v_per_c.max(unit_v);
            }
        }
        sample_t_ns.push(t_s * 1e9);
        sample_unit_i.push(bi_exp_current_a(t_s, 1.0, ref_tr, ref_tf));
        sample_unit_v.push(unit_v);
    }

    let mut peak_voltages_mv = Vec::with_capacity(sensor.events.len());
    let mut rep_charge_c = 0.0_f64;
    for ev in &sensor.events {
        let q_c = ev.total_charge_pc * 1e-12;
        if q_c > rep_charge_c {
            rep_charge_c = q_c;
        }
        let v_mv = q_c * unit_peak_v_per_c * 1e3 + rng.next_normal(0.0, noise_rms_mv);
        peak_voltages_mv.push(apply_output_rail(v_mv.max(0.0), rail_mv).0);
    }

    let sample_current_ua: Vec<f64> = sample_unit_i
        .iter()
        .map(|i| i * rep_charge_c * 1e6)
        .collect();
    let sample_voltage_mv: Vec<f64> = sample_unit_v
        .iter()
        .map(|v| (v * rep_charge_c * 1e3 + rng.next_normal(0.0, noise_rms_mv)).min(rail_mv))
        .collect();

    ElectronicsArtifact {
        backend: "lod0-behavioral-tia".to_string(),
        output_rail_mv: rail_mv,
        feedback_r_ohm,
        bandwidth_mhz,
        baseline_noise_rms_mv: noise_rms_mv,
        peak_voltages_mv,
        sample_t_ns,
        sample_current_ua,
        sample_voltage_mv,
    }
}

fn analysis_rail_mv(e: &ElectronicsArtifact) -> f64 {
    if e.output_rail_mv > 0.0 {
        e.output_rail_mv
    } else {
        DEFAULT_OUTPUT_RAIL_MV
    }
}

pub fn run_analysis(
    transport: &TransportArtifact,
    sensor: &SensorArtifact,
    electronics: &ElectronicsArtifact,
    mca_bins: usize,
) -> AnalysisArtifact {
    let mca = compute_mca_spectrum(&electronics.peak_voltages_mv, mca_bins);
    let n = sensor.events.len().max(1) as f64;
    let mean_charge_pc = sensor.events.iter().map(|e| e.total_charge_pc).sum::<f64>() / n;
    let mean_peak_mv = electronics.peak_voltages_mv.iter().sum::<f64>() / n;
    let detected_fraction_pct =
        (transport.interacting_events as f64) / (transport.total_primaries.max(1) as f64) * 100.0;
    let rail = analysis_rail_mv(electronics);

    // Calibrate keV <-> mV scale from unclipped event-by-event (edep_kev, v_mv) pairs,
    // anchored to exact fitted photopeak for monoenergetic gamma runs.
    let mut num_ev = 0.0;
    let mut den_vv = 0.0;
    let noise_floor = electronics.baseline_noise_rms_mv * 3.0;
    for (ev, &v_mv) in transport
        .events
        .iter()
        .zip(electronics.peak_voltages_mv.iter())
    {
        if v_mv > noise_floor && v_mv < rail * 0.96 && ev.edep_kev > 0.0 {
            num_ev += ev.edep_kev * v_mv;
            den_vv += v_mv * v_mv;
        }
    }
    let ols_kev_per_mv = if den_vv > 1e-9 { num_ev / den_vv } else { 0.0 };
    let primary_energy_kev = transport.source_energy_kev.max(1.0);
    let has_pileup = transport.events.iter().any(|e| e.interaction == "pileup");
    let energy_scale_kev_per_mv = if transport.isotope.is_none() && !has_pileup {
        mca.fit
            .as_ref()
            .filter(|f| {
                if !(f.mean_mv > 1.0 && f.mean_mv < rail * 0.96) {
                    return false;
                }
                let fit_scale = primary_energy_kev / f.mean_mv;
                ols_kev_per_mv <= 0.0
                    || ((fit_scale - ols_kev_per_mv).abs() / ols_kev_per_mv) < 0.25
            })
            .map(|f| primary_energy_kev / f.mean_mv)
            .unwrap_or(ols_kev_per_mv)
    } else if ols_kev_per_mv > 0.0 {
        ols_kev_per_mv
    } else {
        mca.fit
            .as_ref()
            .filter(|f| f.mean_mv > 1.0)
            .map(|f| primary_energy_kev / f.mean_mv)
            .unwrap_or(1.0)
    };

    let mut spectral_markers = Vec::new();
    if energy_scale_kev_per_mv > 1e-9 {
        let to_mv = |e_kev: f64| e_kev / energy_scale_kev_per_mv;
        if let Some(iso_id) = transport.isotope.as_deref() {
            let specs: Vec<&IsotopeSpec> = iso_id
                .split('+')
                .filter_map(|tok| lookup_isotope(tok.trim()))
                .collect();
            if specs.len() > 1 {
                let mut max_gamma_kev = 0.0_f64;
                for spec in &specs {
                    if spec.lines.is_empty() {
                        spectral_markers.push(SpectralFeatureMarker {
                            kind: "mip".to_string(),
                            label: format!("{} MIP", spec.id),
                            energy_kev: primary_energy_kev,
                            position_mv: to_mv(primary_energy_kev),
                        });
                    } else {
                        max_gamma_kev = max_gamma_kev.max(spec.primary_energy_kev);
                        for line in spec.lines {
                            if line.intensity >= 0.06 {
                                spectral_markers.push(SpectralFeatureMarker {
                                    kind: "photopeak".to_string(),
                                    label: line.label.to_string(),
                                    energy_kev: line.energy_kev,
                                    position_mv: to_mv(line.energy_kev),
                                });
                            }
                        }
                    }
                }
                if max_gamma_kev >= 80.0 {
                    let ec = compton_edge_kev(max_gamma_kev);
                    let ebs = backscatter_peak_kev(max_gamma_kev);
                    spectral_markers.push(SpectralFeatureMarker {
                        kind: "compton-edge".to_string(),
                        label: format!("Compton Edge ({ec:.1} keV)"),
                        energy_kev: ec,
                        position_mv: to_mv(ec),
                    });
                    spectral_markers.push(SpectralFeatureMarker {
                        kind: "backscatter".to_string(),
                        label: format!("Backscatter ({ebs:.1} keV)"),
                        energy_kev: ebs,
                        position_mv: to_mv(ebs),
                    });
                }
            } else if let Some(spec) = specs.first().copied() {
                if spec.lines.is_empty() {
                    spectral_markers.push(SpectralFeatureMarker {
                        kind: "mip".to_string(),
                        label: format!("MIP Peak ({primary_energy_kev:.0} keV)"),
                        energy_kev: primary_energy_kev,
                        position_mv: to_mv(primary_energy_kev),
                    });
                } else {
                    for line in spec.lines {
                        if line.intensity >= 0.06 {
                            spectral_markers.push(SpectralFeatureMarker {
                                kind: "photopeak".to_string(),
                                label: line.label.to_string(),
                                energy_kev: line.energy_kev,
                                position_mv: to_mv(line.energy_kev),
                            });
                        }
                    }
                    let ec = compton_edge_kev(spec.primary_energy_kev);
                    let ebs = backscatter_peak_kev(spec.primary_energy_kev);
                    spectral_markers.push(SpectralFeatureMarker {
                        kind: "compton-edge".to_string(),
                        label: format!("Compton Edge ({ec:.1} keV)"),
                        energy_kev: ec,
                        position_mv: to_mv(ec),
                    });
                    spectral_markers.push(SpectralFeatureMarker {
                        kind: "backscatter".to_string(),
                        label: format!("Backscatter ({ebs:.1} keV)"),
                        energy_kev: ebs,
                        position_mv: to_mv(ebs),
                    });
                }
            }
        } else {
            spectral_markers.push(SpectralFeatureMarker {
                kind: "photopeak".to_string(),
                label: format!("Photopeak ({primary_energy_kev:.1} keV)"),
                energy_kev: primary_energy_kev,
                position_mv: to_mv(primary_energy_kev),
            });
            if primary_energy_kev >= 80.0 {
                let ec = compton_edge_kev(primary_energy_kev);
                let ebs = backscatter_peak_kev(primary_energy_kev);
                spectral_markers.push(SpectralFeatureMarker {
                    kind: "compton-edge".to_string(),
                    label: format!("Compton Edge ({ec:.1} keV)"),
                    energy_kev: ec,
                    position_mv: to_mv(ec),
                });
                spectral_markers.push(SpectralFeatureMarker {
                    kind: "backscatter".to_string(),
                    label: format!("Backscatter ({ebs:.1} keV)"),
                    energy_kev: ebs,
                    position_mv: to_mv(ebs),
                });
            }
        }
        if has_pileup {
            let e_sum = 2.0 * primary_energy_kev;
            spectral_markers.push(SpectralFeatureMarker {
                kind: "sum-peak".to_string(),
                label: format!("2Eγ Pile-Up Sum ({e_sum:.1} keV)"),
                energy_kev: e_sum,
                position_mv: to_mv(e_sum),
            });
        }
    }

    AnalysisArtifact {
        mca,
        detected_fraction_pct,
        mean_charge_pc,
        mean_peak_mv,
        baseline_noise_rms_mv: electronics.baseline_noise_rms_mv,
        effective_qe_or_pde: sensor.effective_qe_or_pde,
        clipped_fraction_pct: clipped_fraction_pct(&electronics.peak_voltages_mv, rail),
        energy_scale_kev_per_mv,
        primary_energy_kev,
        spectral_markers,
        dead_time: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mean_var(xs: &[f64]) -> (f64, f64) {
        let n = xs.len() as f64;
        let m = xs.iter().sum::<f64>() / n;
        let v = xs.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0);
        (m, v)
    }

    fn rel_err(a: f64, b: f64) -> f64 {
        (a - b).abs() / b.abs()
    }

    #[test]
    fn bias_scaling_identity_at_nominal_and_zero_below_breakdown() {
        let s = sipm_bias_scaling(40.7, 38.0, 2.7, 3.0);
        assert!((s.gain - 1.0).abs() < 1e-12 && (s.pde - 1.0).abs() < 1e-12);
        let off = sipm_bias_scaling(37.0, 38.0, 2.7, 3.0);
        assert_eq!((off.gain, off.crosstalk, off.pde), (0.0, 0.0, 0.0));
    }

    #[test]
    fn bias_scaling_gain_linear_pde_saturating() {
        let lo = sipm_bias_scaling(39.35, 38.0, 2.7, 3.0);
        let hi = sipm_bias_scaling(43.4, 38.0, 2.7, 3.0);
        assert!((lo.gain - 0.5).abs() < 1e-12 && (hi.gain - 2.0).abs() < 1e-12);
        assert!(lo.pde > 0.5 && hi.pde < 2.0);
    }

    #[test]
    fn breakdown_and_dcr_temperature_laws() {
        assert_eq!(breakdown_at_temperature(38.0, 34.0, 298.15, 298.15), 38.0);
        assert!((breakdown_at_temperature(38.0, 34.0, 308.15, 298.15) - 38.34).abs() < 1e-12);
        assert!((breakdown_at_temperature(38.0, 34.0, 288.15, 298.15) - 37.66).abs() < 1e-12);
        assert_eq!(dcr_temperature_factor(298.15, 298.15, 8.0), 1.0);
        assert!((dcr_temperature_factor(314.15, 298.15, 8.0) - 4.0).abs() < 1e-12);
        assert!((dcr_temperature_factor(290.15, 298.15, 8.0) - 0.5).abs() < 1e-12);
        assert_eq!(dcr_temperature_factor(350.0, 298.15, 0.0), 1.0);
    }

    fn lyso() -> LoadedComponent {
        df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap()
        .get("scint.lyso_ce")
        .unwrap()
        .clone()
    }

    #[test]
    fn rayleigh_form_factor_and_angular_sampler() {
        // F(0) = Z, monotone fall; Lu at x = 0.5 1/Å is about half of Z (Molière–Thomas–Fermi)
        assert!((moliere_form_factor(0.0, 71.0) - 71.0).abs() < 1e-12);
        let f = moliere_form_factor(5e7, 71.0);
        assert!(f > 30.0 && f < 45.0, "{f}");
        assert!(moliere_form_factor(1e8, 71.0) < f);
        assert!(RayleighSampler::new(&[]).is_none());
        assert!(RayleighSampler::new(&[(999, 1.0)]).is_none());
        let r = RayleighSampler::new(&mass_fractions(&lyso())).unwrap();
        let mut rng = Rng::new(5);
        let median_deg = |rng: &mut Rng, e: f64| {
            let mut a: Vec<f64> = (0..20_000)
                .map(|_| r.sample_cos(rng, e).acos().to_degrees())
                .collect();
            a.sort_by(f64::total_cmp);
            a[a.len() / 2]
        };
        let (m_low, m_122, m_511) = (
            median_deg(&mut rng, 5.0),
            median_deg(&mut rng, 122.0),
            median_deg(&mut rng, 511.0),
        );
        // screening narrows the cone ~1/E; at a few keV the Thomson shape (median 90°) returns
        assert!(m_511 < m_122 && m_122 < m_low, "{m_511} {m_122} {m_low}");
        assert!(m_511 > 1.0 && m_511 < 10.0, "{m_511}");
        assert!(m_low > 45.0, "{m_low}");
    }

    /// Compton continuum vs the committed Geant4 deposit histogram (511 keV, 3×3×20 mm,
    /// 100k primaries; validation/benchmarks/b_speed_accuracy/results/hist_edep.csv, column lod1).
    /// The first diagnostic (single-scatter LOD-0) differed by 3.1 pp in the < 100 keV share and by
    /// 7.9 keV in the mean deposit; the criterion is half of that.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn compton_continuum_matches_geant4_histogram() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/benchmarks/b_speed_accuracy/results/hist_edep.csv"
        ))
        .unwrap();
        let mut lines = text.lines();
        let head: Vec<&str> = lines.next().unwrap().split(',').collect();
        let col = head.iter().position(|h| *h == "lod1").unwrap();
        let (mut n, mut low, mut sum) = (0.0, 0.0, 0.0);
        for l in lines {
            let f: Vec<f64> = l.split(',').map(|v| v.parse().unwrap()).collect();
            let c = f[col];
            n += c;
            sum += c * 0.5 * (f[0] + f[1]);
            if f[1] <= 100.0 {
                low += c;
            }
        }
        let (g4_low, g4_mean) = (100.0 * low / n, sum / n);
        let tr = run_lod0_transport(511.0, 100_000, 20.0, &lyso(), 2026);
        let e: Vec<f64> = tr.events.iter().map(|e| e.edep_kev).collect();
        let m = e.len() as f64;
        let low0 = 100.0 * e.iter().filter(|&&v| v < 100.0).count() as f64 / m;
        let mean0 = e.iter().sum::<f64>() / m;
        assert!(
            (low0 - g4_low).abs() <= 1.55,
            "<100 keV {low0} vs G4 {g4_low}"
        );
        assert!(
            (mean0 - g4_mean).abs() <= 3.95,
            "mean {mean0} vs G4 {g4_mean}"
        );
    }

    #[test]
    fn rayleigh_only_histories_leave_no_event() {
        // a crystal where every photon scatters coherently once and escapes: no deposit, no event
        let mut s = lyso();
        for name in ["mu_pe_per_cm", "mu_compton_per_cm"] {
            let t = s.curves.get_mut(name).unwrap();
            for p in t.points.iter_mut() {
                p.y = 1e-12;
            }
        }
        let tr = run_lod0_transport(511.0, 2000, 20.0, &s, 3);
        assert!(tr.interacting_events < 5, "{}", tr.interacting_events);
        assert!(tr.events.iter().all(|e| e.edep_kev > 0.0));
    }

    fn sipm_with(params: &[(&str, f64)]) -> (LoadedComponent, LoadedComponent) {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let mut sipm = cat.get("hamamatsu.s14160_3050hs").unwrap().clone();
        // start temperature independent; the test adds the temperature model explicitly
        for k in [
            "breakdown_temp_coeff_mv_per_k",
            "dcr_doubling_temperature_k",
            "reference_temperature_k",
        ] {
            sipm.manifest.parameters.remove(k);
        }
        for (k, v) in params {
            sipm.manifest.parameters.insert(k.to_string(), *v);
        }
        (cat.get("scint.lyso_ce").unwrap().clone(), sipm)
    }

    /// results are identical for any number of threads (fixed RNG blocks / streams).
    #[test]
    fn transport_sensor_and_timing_do_not_depend_on_the_thread_count() {
        let (scint, sipm) = sipm_with(&[]);
        let run = |threads: usize| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    // 3 RNG blocks, the last one partial
                    let tr = run_lod0_transport(511.0, 2 * RNG_BLOCK + 1234, 20.0, &scint, 7);
                    let se = run_sensor_response(
                        &tr,
                        &scint,
                        &sipm,
                        0.9,
                        40.7,
                        298.15,
                        Default::default(),
                        7,
                    );
                    let idx: Vec<usize> = (0..se.events.len().min(300)).collect();
                    let p = timing::TimingParams {
                        scint_rise_ns: 0.1,
                        scint_decay_ns: 40.0,
                        transit_sigma_ns: 0.1,
                        sensor_rise_ns: 1.0,
                        sensor_fall_ns: 35.0,
                        feedback_r_ohm: 50.0,
                        bandwidth_mhz: 150.0,
                        noise_rms_mv: 0.1,
                        le_threshold_mv: None,
                        cfd_fraction: 0.2,
                        dt_ns: 0.05,
                    };
                    let ti = timing::run_timing(&se, &idx, "all", &p, 7);
                    (
                        serde_json::to_string(&tr).unwrap(),
                        serde_json::to_string(&se).unwrap(),
                        serde_json::to_string(&ti).unwrap(),
                    )
                })
        };
        let one = run(1);
        for t in [2, 5] {
            let many = run(t);
            assert!(one.0 == many.0, "transport differs with {t} threads");
            assert!(one.1 == many.1, "sensor differs with {t} threads");
            assert!(one.2 == many.2, "timing differs with {t} threads");
        }
        // different blocks draw different numbers (no accidental stream reuse)
        assert_ne!(Rng::stream(7, 0).next_u64(), Rng::stream(7, 1).next_u64());
    }

    #[test]
    fn sensor_temperature_shifts_overvoltage_gain_and_dark_rate() {
        let temp = [
            ("breakdown_temp_coeff_mv_per_k", 34.0),
            ("dcr_doubling_temperature_k", 8.0),
            ("reference_temperature_k", 298.15),
        ];
        let (scint, plain) = sipm_with(&[]);
        let (_, hot) = sipm_with(&temp);
        let tr = run_lod0_transport(511.0, 300, 20.0, &scint, 3);
        let bias = 38.0 + 2.7;
        let at = |s: &LoadedComponent, t: f64| {
            run_sensor_response(&tr, &scint, s, 0.4, bias, t, Default::default(), 9)
        };

        // At the reference temperature the temperature model changes nothing (bit-identical).
        let a = at(&plain, 298.15);
        let b = at(&hot, 298.15);
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );
        let op = a.operating_point.as_ref().unwrap();
        assert!(rel_err(op.gain, 2.5e6) < 1e-12 && rel_err(op.dark_count_rate_kcps, 500.0) < 1e-12);
        assert!((op.overvoltage_v.unwrap() - 2.7).abs() < 1e-12);
        // Without temperature parameters the sensor does not depend on T.
        let p = at(&plain, 318.15);
        assert_eq!(p.operating_point.as_ref().unwrap().gain, op.gain);

        // +10 K: V_br + 0.34 V → Vov 2.36 V; gain, crosstalk ~ Vov; DCR ~ Vov · 2^(10/8).
        let h = at(&hot, 308.15);
        let op = h.operating_point.as_ref().unwrap();
        let k = 2.36 / 2.7;
        assert!((op.breakdown_v.unwrap() - 38.34).abs() < 1e-9);
        assert!((op.overvoltage_v.unwrap() - 2.36).abs() < 1e-9);
        assert!(rel_err(op.gain, 2.5e6 * k) < 1e-9);
        assert!(rel_err(op.crosstalk_prob, 0.07 * k) < 1e-9);
        assert!(rel_err(op.dark_count_rate_kcps, 500.0 * k * 2f64.powf(1.25)) < 1e-9);
        assert!(op.pde_effective < a.operating_point.as_ref().unwrap().pde_effective);
        // Less gain → less mean charge per event.
        let mean_q = |s: &SensorArtifact| {
            s.events.iter().map(|e| e.total_charge_pc).sum::<f64>() / s.events.len() as f64
        };
        assert!(mean_q(&h) < 0.9 * mean_q(&a));
    }

    #[test]
    fn pmt_spe_mixture_mean_is_gain_and_variance_matches() {
        let (s, f, mu) = (0.35, 0.15, 0.2);
        let m = PmtModel::new(1.0, s, f, mu);
        // mean SPE charge stays the nominal gain
        assert!(rel_err((1.0 - f) * m.q_main_c + f * mu * m.q_main_c, 1.0) < 1e-12);
        let qm = m.q_main_c;
        let e2 = (1.0 - f) * qm * qm * (1.0 + s * s) + f * 2.0 * (mu * qm).powi(2);
        let var_spe = e2 - 1.0;
        let n = 20u64;
        let mut rng = Rng::new(5);
        let qs: Vec<f64> = (0..60_000).map(|_| m.charge(&mut rng, n)).collect();
        let (mean, var) = mean_var(&qs);
        assert!(rel_err(mean, n as f64) < 0.005, "mean {mean}");
        assert!(
            rel_err(var, n as f64 * var_spe) < 0.03,
            "var {var} vs {}",
            n as f64 * var_spe
        );
    }

    #[test]
    fn pmt_spe_pdf_normalized_and_peak_to_valley_behaves() {
        for &(s, f) in &[(0.35, 0.0), (0.35, 0.1), (0.5, 0.3)] {
            let m = PmtModel::new(1.0, s, f, 0.2);
            let n = 200_000;
            let dq = 20.0 / n as f64;
            let integral: f64 = (0..n).map(|i| m.spe_pdf((i as f64 + 0.5) * dq) * dq).sum();
            assert!(
                (integral - 1.0).abs() < 2e-3,
                "s={s} f={f}: ∫pdf = {integral}"
            );
        }
        assert_eq!(PmtModel::new(1.0, 0.35, 0.0, 0.2).peak_to_valley(), None);
        let pv: Vec<f64> = [0.02, 0.05, 0.1, 0.2]
            .iter()
            .map(|&f| PmtModel::new(1.0, 0.35, f, 0.2).peak_to_valley().unwrap())
            .collect();
        assert!(pv.windows(2).all(|w| w[0] > w[1]) && pv[3] > 1.0, "{pv:?}");
        assert!((ln_gamma(5.0) - 24f64.ln()).abs() < 1e-12);
        assert!((ln_gamma(0.5) - PI.sqrt().ln()).abs() < 1e-12);
    }

    #[test]
    fn pmt_dark_counts_and_afterpulses_follow_parameters() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let base = cat.get("hamamatsu.r9880u_110").unwrap();
        let tr = run_lod0_transport(511.0, 3000, 20.0, scint, 3);
        let mean_q = |s: &SensorArtifact| {
            s.events.iter().map(|e| e.total_charge_pc).sum::<f64>() / s.events.len() as f64
        };
        let mean_pe = |s: &SensorArtifact| {
            s.events.iter().map(|e| e.n_fired_or_pe as f64).sum::<f64>() / s.events.len() as f64
        };
        let a = run_sensor_response(&tr, scint, base, 0.4, 1000.0, 300.0, Default::default(), 9);
        let mut noisy = base.clone();
        for (k, v) in [
            ("dark_count_rate_kcps", 2.0e4), // 20 MHz → 20 dark pe per 1 µs window
            ("integration_window_ns", 1000.0),
            ("afterpulse_prob", 0.05),
            ("afterpulse_charge_weight", 1.0),
        ] {
            noisy.manifest.parameters.insert(k.into(), v);
        }
        let b = run_sensor_response(
            &tr,
            scint,
            &noisy,
            0.4,
            1000.0,
            300.0,
            Default::default(),
            9,
        );
        let op = b.operating_point.as_ref().unwrap();
        assert!(rel_err(op.dark_counts_per_event, 20.0) < 1e-9);
        // mean charge per pe = gain e; expected extra: (dark + ap·(pe + dark)) pe
        let q1 = 2.0e6 * E_CHARGE * 1e12;
        let pe = mean_pe(&a);
        let expect = (pe + 20.0 + 0.05 * (pe + 20.0)) * q1;
        assert!(
            rel_err(mean_q(&b), expect) < 0.01,
            "{} vs {expect}",
            mean_q(&b)
        );
        assert!(rel_err(mean_q(&a), pe * q1) < 0.01);
    }

    #[test]
    fn pmt_operating_point_has_no_sipm_terms() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let pmt = cat.get("hamamatsu.r9880u_110").unwrap();
        let tr = run_lod0_transport(511.0, 50, 20.0, scint, 3);
        let s = run_sensor_response(&tr, scint, pmt, 0.4, 1000.0, 300.0, Default::default(), 9);
        let op = s.operating_point.unwrap();
        assert_eq!(
            (op.breakdown_v, op.overvoltage_v, op.num_microcells),
            (None, None, None)
        );
        assert_eq!((op.crosstalk_prob, op.dark_count_rate_kcps), (0.0, 0.0));
    }

    #[test]
    fn dark_counts_add_poisson_mean_charge() {
        let m = SipmModel {
            n_cells: 1_000_000,
            crosstalk: 0.0,
            q_single_c: 1.0,
            gain_spread: 0.0,
        };
        let noise = SipmNoise {
            dark_mean: 2.0,
            ap_prob: 0.0,
            ap_weight: 0.0,
        };
        let mut rng = Rng::new(61);
        let qs: Vec<f64> = (0..40_000)
            .map(|_| sipm_charge_with_noise(&mut rng, 0, &m, &noise).1)
            .collect();
        let (mean, _) = mean_var(&qs);
        assert!(rel_err(mean, 2.0) < 0.01, "dark mean {mean} vs 2.0");
    }

    #[test]
    fn afterpulses_add_weighted_binomial_charge() {
        let m = SipmModel {
            n_cells: 1_000_000,
            crosstalk: 0.0,
            q_single_c: 1.0,
            gain_spread: 0.0,
        };
        let noise = SipmNoise {
            dark_mean: 0.0,
            ap_prob: 0.1,
            ap_weight: 0.5,
        };
        let mut rng = Rng::new(62);
        let qs: Vec<f64> = (0..20_000)
            .map(|_| sipm_charge_with_noise(&mut rng, 1000, &m, &noise).1)
            .collect();
        let (mean, _) = mean_var(&qs);
        // E[fired] = N(1-(1-1/N)^n) ~ 999.5 ; E[q] = fired * (1 + p * w)
        let n_cells = 1_000_000.0_f64;
        let fired = n_cells * (1.0 - (1000.0 * (-1.0 / n_cells).ln_1p()).exp());
        let expected = fired * (1.0 + 0.1 * 0.5);
        assert!(
            rel_err(mean, expected) < 0.002,
            "ap mean {mean} vs {expected}"
        );
    }

    // (E_keV, L_mm, Geant4 interaction %, Geant4 full-energy %) from validation/g4_lyso_3x3_reference.csv
    const G4_REF: [(f64, f64, f64, f64); 12] = [
        (122.0, 5.0, 99.58, 98.76),
        (122.0, 10.0, 99.82, 98.98),
        (122.0, 20.0, 99.83, 98.99),
        (511.0, 5.0, 32.15, 14.95),
        (511.0, 10.0, 53.81, 26.17),
        (511.0, 20.0, 78.48, 38.92),
        (662.0, 5.0, 26.23, 9.02),
        (662.0, 10.0, 45.58, 16.45),
        (662.0, 20.0, 70.01, 26.06),
        (1275.0, 5.0, 17.34, 2.72),
        (1275.0, 10.0, 31.89, 5.43),
        (1275.0, 20.0, 53.40, 9.39),
    ];

    fn g4_ref_errors(leff_mm: f64) -> Vec<(f64, f64, f64, f64)> {
        g4_errors_for(&G4_REF, leff_mm)
    }

    fn g4_errors_for(refs: &[(f64, f64, f64, f64)], leff_mm: f64) -> Vec<(f64, f64, f64, f64)> {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let n = 200_000usize;
        refs.iter()
            .map(|&(e, l, g4_int, g4_full)| {
                let t = lod0_transport_tabulated(
                    &SourceModel::mono_pencil(e),
                    n,
                    l,
                    CrystalShape::Box {
                        half_x_mm: leff_mm,
                        half_y_mm: leff_mm,
                    },
                    scint,
                    7,
                )
                .unwrap();
                let int_pct = 100.0 * t.interacting_events as f64 / n as f64;
                let full = t.events.iter().filter(|ev| ev.edep_kev >= e - 3.0).count();
                let full_pct = 100.0 * full as f64 / n as f64;
                (e, l, int_pct - g4_int, full_pct - g4_full)
            })
            .collect()
    }

    // Holdout: (E_keV, L_mm, G4 interaction %, G4 full-energy %), validation/g4_lyso_holdout.csv
    const G4_HOLDOUT: [(f64, f64, f64, f64); 8] = [
        (200.0, 15.0, 98.85, 93.24),
        (300.0, 15.0, 90.34, 71.70),
        (400.0, 8.0, 56.52, 34.89),
        (400.0, 20.0, 86.73, 55.01),
        (600.0, 12.0, 54.97, 22.58),
        (900.0, 6.0, 24.70, 5.91),
        (900.0, 15.0, 51.18, 13.24),
        (1500.0, 10.0, 29.46, 4.13),
    ];

    #[test]
    fn lod0_transport_predicts_geant4_holdout() {
        let errs = g4_errors_for(&G4_HOLDOUT, DEFAULT_LATERAL_HALF_MM);
        for (e, l, di, df) in &errs {
            println!("HOLDOUT E={e} L={l}: d_int={di:+.2} d_full={df:+.2}");
        }
        for (e, l, di, df) in errs {
            assert!(
                di.abs() < 2.0,
                "holdout interaction off at E={e} L={l}: {di:+.2}"
            );
            assert!(
                df.abs() < 3.0,
                "holdout full-energy off at E={e} L={l}: {df:+.2}"
            );
        }
    }

    #[test]
    fn lod0_continuum_matches_geant4_511_20mm() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let t = run_lod0_transport(511.0, 300_000, 20.0, scint, 7);
        let n = t.events.len() as f64;
        let mean = t.events.iter().map(|e| e.edep_kev).sum::<f64>() / n;
        let low = t.events.iter().filter(|e| e.edep_kev < 100.0).count() as f64 / n * 100.0;
        let cont: Vec<f64> = t
            .events
            .iter()
            .map(|e| e.edep_kev)
            .filter(|&v| v < 508.0)
            .collect();
        let cmean = cont.iter().sum::<f64>() / cont.len() as f64;
        println!("CONT mean={mean:.2} (G4 340.28) cont_mean={cmean:.2} (G4 171.17) below100={low:.2} (G4 14.86)");
        assert!((mean - 340.28).abs() < 3.0, "mean deposit {mean}");
        assert!((cmean - 171.17).abs() < 6.0, "continuum mean {cmean}");
        assert!((low - 14.86).abs() < 1.5, "below-100 share {low}");
    }

    #[test]
    fn coupling_factor_cases() {
        let b3 = CrystalShape::Box {
            half_x_mm: 1.5,
            half_y_mm: 1.5,
        };
        let b12 = CrystalShape::Box {
            half_x_mm: 6.0,
            half_y_mm: 6.0,
        };
        assert!((coupling_area_factor(&b3, 3.0) - 1.0).abs() < 1e-12);
        assert!((coupling_area_factor(&b12, 3.0) - 9.0 / 144.0).abs() < 1e-12);
        // sensor larger than the crystal face: capped at 1
        assert_eq!(coupling_area_factor(&b3, 6.0), 1.0);
        let cyl = CrystalShape::Cylinder { radius_mm: 3.0 };
        let want = 9.0 / (std::f64::consts::PI * 9.0);
        assert!((coupling_area_factor(&cyl, 3.0) - want).abs() < 1e-12);
    }

    #[test]
    fn exit_distance_geometry_cases() {
        let b = CrystalShape::Box {
            half_x_mm: 1.0,
            half_y_mm: 3.0,
        };
        assert!((b.exit_distance_mm([0.0, 0.0, 5.0], [1.0, 0.0, 0.0], 10.0) - 1.0).abs() < 1e-12);
        assert!((b.exit_distance_mm([0.0, 0.0, 5.0], [0.0, 1.0, 0.0], 10.0) - 3.0).abs() < 1e-12);
        assert!((b.exit_distance_mm([0.0, 0.0, 5.0], [0.0, 0.0, 1.0], 10.0) - 5.0).abs() < 1e-12);
        let c = CrystalShape::Cylinder { radius_mm: 2.0 };
        assert!((c.exit_distance_mm([0.0, 0.0, 5.0], [1.0, 0.0, 0.0], 10.0) - 2.0).abs() < 1e-12);
        assert!((c.exit_distance_mm([1.0, 0.0, 5.0], [1.0, 0.0, 0.0], 10.0) - 1.0).abs() < 1e-12);
        assert!((c.exit_distance_mm([0.0, 0.0, 5.0], [0.0, 0.0, 1.0], 10.0) - 5.0).abs() < 1e-12);
    }

    /// Closed triangle mesh of an axis-aligned box [lo, hi] (consistent outward winding).
    fn box_tris(lo: [f64; 3], hi: [f64; 3]) -> Vec<[[f64; 3]; 3]> {
        let v = |i: usize| {
            [
                if i & 1 == 0 { lo[0] } else { hi[0] },
                if i & 2 == 0 { lo[1] } else { hi[1] },
                if i & 4 == 0 { lo[2] } else { hi[2] },
            ]
        };
        let quads = [
            [0, 2, 3, 1],
            [4, 5, 7, 6],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 4, 6, 2],
            [1, 3, 7, 5],
        ];
        quads
            .iter()
            .flat_map(|q| [[v(q[0]), v(q[1]), v(q[2])], [v(q[0]), v(q[2]), v(q[3])]])
            .collect()
    }

    /// Hexagonal prism, circumradius r (vertex on +x), z in [z0, z0 + l].
    fn hex_tris(r: f64, z0: f64, l: f64) -> Vec<[[f64; 3]; 3]> {
        let ring = |z: f64| -> Vec<[f64; 3]> {
            (0..6)
                .map(|i| {
                    let t = std::f64::consts::TAU * i as f64 / 6.0;
                    [r * t.cos(), r * t.sin(), z]
                })
                .collect()
        };
        let (b, t) = (ring(z0), ring(z0 + l));
        let (cb, ct) = ([0.0, 0.0, z0], [0.0, 0.0, z0 + l]);
        let mut out = Vec::new();
        for i in 0..6 {
            let j = (i + 1) % 6;
            out.push([cb, b[j], b[i]]);
            out.push([ct, t[i], t[j]]);
            out.push([b[i], b[j], t[j]]);
            out.push([b[i], t[j], t[i]]);
        }
        out
    }

    #[test]
    fn convex_polyhedron_geometry() {
        let r = 2.0;
        let hex = CrystalShape::convex_from_triangles(&hex_tris(r, -10.0, 20.0)).unwrap();
        let CrystalShape::Polyhedron {
            planes,
            readout_area_mm2,
        } = &hex
        else {
            panic!()
        };
        assert_eq!(planes.len(), 8);
        assert!((readout_area_mm2 - 1.5 * 3f64.sqrt() * r * r).abs() < 1e-9);
        let (z_in, z_out) = hex.axis_chord_mm(0.0).unwrap();
        assert!((z_in + 10.0).abs() < 1e-12 && (z_out - 10.0).abs() < 1e-12);
        // vertex on +x at r, flat on ±y at r √3/2
        let o = [0.0, 0.0, 0.0];
        assert!((hex.exit_distance_mm(o, [1.0, 0.0, 0.0], 0.0) - r).abs() < 1e-12);
        assert!((hex.exit_distance_mm(o, [0.0, 1.0, 0.0], 0.0) - r * 0.75f64.sqrt()).abs() < 1e-12);
        assert!((hex.exit_distance_mm(o, [0.0, 0.0, -1.0], 0.0) - 10.0).abs() < 1e-12);
        // the same box as a mesh and as a native shape
        let mesh_box =
            CrystalShape::convex_from_triangles(&box_tris([-1.5, -1.5, 0.0], [1.5, 1.5, 20.0]))
                .unwrap();
        assert!((coupling_area_factor(&mesh_box, 3.0) - 1.0).abs() < 1e-12);
        // a beam that misses the crystal, a dented (non-convex) mesh, a flat mesh
        let off = CrystalShape::convex_from_triangles(&box_tris([5.0, -1.0, 0.0], [8.0, 1.0, 5.0]))
            .unwrap();
        assert!(off.axis_chord_mm(0.0).is_none());
        let mut dented = box_tris([-1.5, -1.5, 0.0], [1.5, 1.5, 20.0]);
        for t in dented.iter_mut().flatten() {
            if *t == [1.5, 1.5, 20.0] {
                *t = [1.0, 1.0, 10.0];
            }
        }
        assert!(CrystalShape::convex_from_triangles(&dented)
            .unwrap_err()
            .contains("convex"));
        assert!(CrystalShape::convex_from_triangles(&[]).is_err());
    }

    /// mesh crystals vs Geant4 (validation/g4_lyso_shapes_reference.csv, made by
    /// tools/validation/g4_shape_reference.py; not used to tune anything), ±1.5 pp like the box test.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn mesh_crystals_match_geant4_shape_reference() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/g4_lyso_shapes_reference.csv"
        ))
        .unwrap();
        let frustum = {
            let (lo, hi, h) = (1.5, 1.0, 7.5);
            let b = [[-lo, -lo, -h], [lo, -lo, -h], [lo, lo, -h], [-lo, lo, -h]];
            let t = [[-hi, -hi, h], [hi, -hi, h], [hi, hi, h], [-hi, hi, h]];
            let mut q = vec![[b[0], b[3], b[2], b[1]], [t[0], t[1], t[2], t[3]]];
            q.extend((0..4).map(|i| [b[i], b[(i + 1) % 4], t[(i + 1) % 4], t[i]]));
            q.iter()
                .flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]])
                .collect::<Vec<_>>()
        };
        let scint = lyso();
        let mut lines = text.lines();
        lines.next();
        let mut n_points = 0;
        for l in lines {
            let f: Vec<&str> = l.split(',').collect();
            let e: f64 = f[1].parse().unwrap();
            let (g4_int, g4_full): (f64, f64) = (f[3].parse().unwrap(), f[4].parse().unwrap());
            let tris = match f[0] {
                "hex_af3_l10" => hex_tris(3f64.sqrt(), -5.0, 10.0),
                "hex_af3_l20" => hex_tris(3f64.sqrt(), -10.0, 20.0),
                "frustum_3to2_l15" => frustum.clone(),
                other => panic!("unknown shape {other}"),
            };
            let shape = CrystalShape::convex_from_triangles(&tris).unwrap();
            let n = 100_000;
            let t = run_lod0_transport_shaped(e, n, 0.0, shape, &scint, 99);
            let int = 100.0 * t.interacting_events as f64 / n as f64;
            let full =
                100.0 * t.events.iter().filter(|x| x.edep_kev >= e - 3.0).count() as f64 / n as f64;
            println!(
                "SHAPE {} {e}: int {int:.2} vs {g4_int}, full {full:.2} vs {g4_full}",
                f[0]
            );
            assert!(
                (int - g4_int).abs() <= 1.5,
                "{} {e}: interaction {int} vs {g4_int}",
                f[0]
            );
            assert!(
                (full - g4_full).abs() <= 1.5,
                "{} {e}: full {full} vs {g4_full}",
                f[0]
            );
            n_points += 1;
        }
        assert_eq!(n_points, 6);
    }

    /// source models vs Geant4 (validation/g4_lyso_sources_reference.csv, made by
    /// tools/validation/g4_source_reference.py with the same cone and lines), ±1.5 pp.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn source_models_match_geant4_reference() {
        use df_schema::SourceGeometry as G;
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../validation/g4_lyso_sources_reference.csv"
        ))
        .unwrap();
        let scint = lyso();
        let boxed = CrystalShape::Box {
            half_x_mm: 1.5,
            half_y_mm: 1.5,
        };
        let hex = CrystalShape::convex_from_triangles(&hex_tris(3f64.sqrt(), -10.0, 20.0)).unwrap();
        let r_box = 1.5f64.hypot(1.5);
        // the orchestrator's acceptance radius uses the bounding box (hex: across corners × flats)
        let r_hex = 3f64.sqrt().hypot(1.5);
        let mut n_points = 0;
        for l in text.lines().skip(1) {
            let f: Vec<&str> = l.split(',').collect();
            let (g4_int, g4_full): (f64, f64) = (f[2].parse().unwrap(), f[3].parse().unwrap());
            let (shape, geom, lines, r_acc) = match f[0] {
                "point_d10_cs137_box" => (
                    boxed.clone(),
                    G::Point { distance_mm: 10.0 },
                    "cs137",
                    r_box,
                ),
                "disk_r5_d20_na22_box" => (
                    boxed.clone(),
                    G::Disk {
                        radius_mm: 5.0,
                        distance_mm: 20.0,
                    },
                    "na22",
                    r_box,
                ),
                "beam_r1_co60_box" => (boxed.clone(), G::Beam { radius_mm: 1.0 }, "co60", r_box),
                "point_d50_511_hex" => (hex.clone(), G::Point { distance_mm: 50.0 }, "", r_hex),
                other => panic!("unknown source {other}"),
            };
            let lines = nuclide_lines(lines).unwrap_or_else(|| vec![(511.0, 1.0)]);
            let src = SourceModel::new(&geom, r_acc, lines.clone());
            let n = 200_000;
            let t = run_lod0_transport_source(&src, n, 20.0, shape, &scint, 77);
            let int = 100.0 * t.interacting_events as f64 / n as f64;
            let full = 100.0
                * t.events
                    .iter()
                    .filter(|x| {
                        lines
                            .iter()
                            .any(|&(e, _)| x.edep_kev >= e - 3.0 && x.edep_kev <= e + 0.5)
                    })
                    .count() as f64
                / n as f64;
            println!(
                "SOURCE {}: int {int:.2} vs {g4_int}, full {full:.2} vs {g4_full}",
                f[0]
            );
            assert!(
                (int - g4_int).abs() <= 1.5,
                "{}: interaction {int} vs {g4_int}",
                f[0]
            );
            assert!(
                (full - g4_full).abs() <= 1.5,
                "{}: full {full} vs {g4_full}",
                f[0]
            );
            n_points += 1;
        }
        assert_eq!(n_points, 4);
    }

    #[test]
    fn mesh_box_transports_like_the_native_box() {
        let scint = lyso();
        let n = 100_000;
        let native = CrystalShape::Box {
            half_x_mm: 1.5,
            half_y_mm: 1.5,
        };
        let mesh =
            CrystalShape::convex_from_triangles(&box_tris([-1.5, -1.5, 0.0], [1.5, 1.5, 20.0]))
                .unwrap();
        let stats = |shape: CrystalShape| {
            let t = run_lod0_transport_shaped(511.0, n, 20.0, shape, &scint, 11);
            let full = t.events.iter().filter(|e| e.edep_kev >= 508.0).count();
            (t.interacting_events, full, t.crystal_thickness_mm)
        };
        let (a, b) = (stats(native), stats(mesh));
        assert_eq!((a.0, a.1), (b.0, b.1), "{a:?} vs {b:?}");
        assert!((b.2 - 20.0).abs() < 1e-12);
        // a missed polyhedron gives no events
        let off = CrystalShape::convex_from_triangles(&box_tris([5.0, -1.0, 0.0], [8.0, 1.0, 5.0]))
            .unwrap();
        assert_eq!(
            run_lod0_transport_shaped(511.0, 1000, 5.0, off, &scint, 1).interacting_events,
            0
        );
    }

    #[test]
    fn wider_crystal_and_inscribed_cylinder_order_full_energy_fraction() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let n = 200_000usize;
        let full_pct = |shape: CrystalShape| {
            let t = run_lod0_transport_shaped(511.0, n, 20.0, shape, scint, 7);
            let f = t.events.iter().filter(|e| e.edep_kev >= 508.0).count();
            100.0 * f as f64 / n as f64
        };
        let narrow = full_pct(CrystalShape::Box {
            half_x_mm: 1.5,
            half_y_mm: 1.5,
        });
        let wide = full_pct(CrystalShape::Box {
            half_x_mm: 6.0,
            half_y_mm: 6.0,
        });
        let cyl = full_pct(CrystalShape::Cylinder { radius_mm: 1.5 });
        println!("SHAPE narrow={narrow:.2} wide={wide:.2} cyl(r=1.5)={cyl:.2}");
        assert!(wide > narrow + 2.0, "wide {wide} vs narrow {narrow}");
        assert!(
            cyl < narrow + 0.5,
            "inscribed cylinder {cyl} vs box {narrow}"
        );
    }

    #[test]
    fn lod0_transport_matches_geant4_reference_table() {
        let errs = g4_ref_errors(DEFAULT_LATERAL_HALF_MM);
        for (e, l, di, df) in &errs {
            println!("E={e} L={l}: d_int={di:+.2} d_full={df:+.2}");
        }
        for (e, l, di, df) in errs {
            assert!(di.abs() < 1.5, "interaction off at E={e} L={l}: {di:+.2}");
            assert!(df.abs() < 1.5, "full-energy off at E={e} L={l}: {df:+.2}");
        }
    }

    #[test]
    #[ignore]
    fn dump_lod0_events_511_20mm() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let scint = cat.get("scint.lyso_ce").unwrap();
        let t = run_lod0_transport(511.0, 100_000, 20.0, scint, 7);
        let mut s = String::from("event_id,edep_kev,interaction\n");
        for ev in &t.events {
            s.push_str(&format!(
                "{},{:.4},{}\n",
                ev.event_id, ev.edep_kev, ev.interaction
            ));
        }
        std::fs::write(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../cache/_lod0_events.csv"),
            s,
        )
        .unwrap();
    }

    #[test]
    fn behavioral_rail_parameter_controls_clamp_and_clip_fraction() {
        let events: Vec<SensorPulseEvent> = (0..50)
            .map(|i| SensorPulseEvent {
                event_id: i,
                n_optical_photons: 1000,
                n_fired_or_pe: 500,
                total_charge_pc: 1000.0,
                tau_rise_ns: 1.5,
                tau_fall_ns: 60.0,
            })
            .collect();
        let sensor = SensorArtifact {
            sensor_id: "test".to_string(),
            effective_qe_or_pde: 0.4,
            operating_point: None,
            effective_gain: 1.7e6,
            tts_sigma_ns: 0.085,
            events,
        };
        let low = run_lod0_electronics(&sensor, 50.0, 150.0, 300.0, 300.0, 1);
        assert_eq!(low.output_rail_mv, 300.0);
        assert!(low.peak_voltages_mv.iter().all(|&v| v <= 300.0 + 1e-9));
        assert!(clipped_fraction_pct(&low.peak_voltages_mv, low.output_rail_mv) > 99.0);

        let high = run_lod0_electronics(&sensor, 50.0, 150.0, 300.0, 3300.0, 1);
        assert!(high.peak_voltages_mv.iter().all(|&v| v > 300.0));
        assert_eq!(
            clipped_fraction_pct(&high.peak_voltages_mv, high.output_rail_mv),
            0.0
        );
    }

    #[test]
    fn clipped_fraction_counts_peaks_at_rail() {
        assert_eq!(clipped_fraction_pct(&[], 3300.0), 0.0);
        assert_eq!(clipped_fraction_pct(&[100.0, 200.0], 3300.0), 0.0);
        let f = clipped_fraction_pct(&[100.0, 3300.0, 3300.0, 5000.0], 3300.0);
        assert!((f - 75.0).abs() < 1e-12);
    }

    #[test]
    fn output_rail_clamps_and_flags() {
        assert_eq!(apply_output_rail(1000.0, 3300.0), (1000.0, false));
        assert_eq!(apply_output_rail(13800.0, 3300.0), (3300.0, true));
        assert_eq!(apply_output_rail(3300.0, 3300.0), (3300.0, false));
    }

    #[test]
    fn compton_sampler_matches_klein_nishina() {
        let e = 511.0;
        let edge = compton_edge_kev(e);
        let mut rng = Rng::new(11);
        let xs: Vec<f64> = (0..200_000)
            .map(|_| sample_compton_edep_kev(&mut rng, e))
            .collect();
        assert!(xs.iter().all(|x| (0.0..=edge * (1.0 + 1e-12)).contains(x)));
        assert!(xs.iter().cloned().fold(0.0, f64::max) > 0.99 * edge);

        // Independent Simpson quadrature of the mean energy transfer.
        let alpha = e / ELECTRON_MASS_KEV;
        let n = 20_000usize;
        let (mut num, mut den) = (0.0, 0.0);
        for i in 0..=n {
            let c = -1.0 + 2.0 * i as f64 / n as f64;
            let w = if i == 0 || i == n {
                1.0
            } else if i % 2 == 1 {
                4.0
            } else {
                2.0
            };
            let eps = 1.0 / (1.0 + alpha * (1.0 - c));
            let f = eps * eps * (eps + 1.0 / eps - (1.0 - c * c));
            num += w * f * (1.0 - eps);
            den += w * f;
        }
        let analytic = e * num / den;
        let (m, _) = mean_var(&xs);
        assert!(rel_err(m, analytic) < 0.005, "mean {m} vs {analytic}");
    }

    fn occupied_by_simulation(rng: &mut Rng, hits: u64, cells: usize) -> f64 {
        let mut seen = vec![false; cells];
        for _ in 0..hits {
            seen[(rng.next_f64() * cells as f64) as usize] = true;
        }
        seen.iter().filter(|&&s| s).count() as f64
    }

    #[test]
    fn occupancy_matches_exact_moments_and_direct_simulation() {
        let (cells, hits) = (3531u64, 3341u64);
        let (nc, n) = (cells as f64, hits as f64);
        let p1 = (n * (-1.0 / nc).ln_1p()).exp();
        let p2 = (n * (-2.0 / nc).ln_1p()).exp();
        let mean = nc * (1.0 - p1);
        let var = nc * p1 + nc * (nc - 1.0) * p2 - nc * nc * p1 * p1;

        let mut rng = Rng::new(21);
        let direct: Vec<f64> = (0..4000)
            .map(|_| occupied_by_simulation(&mut rng, hits, cells as usize))
            .collect();
        let (dm, dv) = mean_var(&direct);
        assert!(rel_err(dm, mean) < 0.002, "direct mean {dm} vs {mean}");
        assert!(rel_err(dv, var) < 0.10, "direct var {dv} vs {var}");

        let fast: Vec<f64> = (0..40_000)
            .map(|_| sample_occupied_cells(&mut rng, hits, cells) as f64)
            .collect();
        let (fm, fv) = mean_var(&fast);
        assert!(rel_err(fm, mean) < 0.002, "fast mean {fm} vs {mean}");
        assert!(rel_err(fv, var) < 0.05, "fast var {fv} vs {var}");
        assert!(fv < 0.5 * fm, "occupancy must be strongly sub-Poissonian");
    }

    #[test]
    fn binomial_sampler_moments() {
        let mut rng = Rng::new(31);
        for (n, p) in [(16_352u64, 0.2043), (1000, 0.01), (100, 0.9), (50, 0.5)] {
            let xs: Vec<f64> = (0..40_000)
                .map(|_| sample_binomial(&mut rng, n, p) as f64)
                .collect();
            let (m, v) = mean_var(&xs);
            let (em, ev) = (n as f64 * p, n as f64 * p * (1.0 - p));
            assert!(rel_err(m, em) < 0.01, "n={n} p={p} mean {m} vs {em}");
            assert!(rel_err(v, ev) < 0.06, "n={n} p={p} var {v} vs {ev}");
        }
    }

    #[test]
    fn crosstalk_total_matches_borel_tanner_moments() {
        let mut rng = Rng::new(41);
        let lam = 0.07;
        for primaries in [10u64, 400] {
            let xs: Vec<f64> = (0..40_000)
                .map(|_| sample_crosstalk_total(&mut rng, primaries, lam) as f64)
                .collect();
            let (m, v) = mean_var(&xs);
            let n = primaries as f64;
            let (em, ev) = (n / (1.0 - lam), n * lam / (1.0 - lam).powi(3));
            assert!(rel_err(m, em) < 0.005, "n={primaries} mean {m} vs {em}");
            assert!(rel_err(v, ev) < 0.08, "n={primaries} var {v} vs {ev}");
        }
    }

    #[test]
    fn sipm_chain_matches_analytic_variance_budget() {
        let model = SipmModel {
            n_cells: 3531,
            crosstalk: 0.07,
            q_single_c: 1.0,
            gain_spread: 0.08,
        };
        let (eta, mean_photons) = (0.2043, 16_352.0);
        let mut rng = Rng::new(51);
        let qs: Vec<f64> = (0..20_000)
            .map(|_| {
                let n_ph = rng.next_poisson(mean_photons);
                let n_pe = sample_binomial(&mut rng, n_ph, eta);
                sipm_charge(&mut rng, n_pe, &model).1
            })
            .collect();
        let (m, v) = mean_var(&qs);

        // Closed form: Poisson photons -> Poisson pe -> binomial cell occupancy -> Borel -> gain.
        let (nc, x, s) = (3531.0_f64, 0.07_f64, 0.08_f64);
        let lam = mean_photons * eta / nc;
        let p = 1.0 - (-lam).exp();
        let (mean_f, var_f) = (nc * p, nc * p * (1.0 - p));
        let mean_k = mean_f / (1.0 - x);
        let var_k = var_f / (1.0 - x).powi(2) + mean_f * x / (1.0 - x).powi(3);
        let var_q = var_k + mean_k * s * s;
        assert!(rel_err(m, mean_k) < 0.005, "mean {m} vs {mean_k}");
        assert!(rel_err(v, var_q) < 0.10, "var {v} vs {var_q}");
    }

    #[test]
    fn calibrated_flexray_dcr_temp_scaling_matches_exponential_cooling_law() {
        let s_20c = sipm_dcr_temp_scale(293.15, 0.0525);
        assert!((s_20c - 1.0).abs() < 1e-12);

        // Cooling 20 C -> -20 C (dT = -40 K) reduces DCR by exp(-0.0525 * 40) ~= 0.1224 (~8.2x)
        let s_m20c = sipm_dcr_temp_scale(253.15, 0.0525);
        let expected = (-0.0525_f64 * 40.0).exp();
        assert!((s_m20c - expected).abs() < 1e-12);
        assert!(s_m20c < 0.13 && s_m20c > 0.11);
    }

    #[test]
    fn sensor_calib_override_defaults_to_none_and_accepts_flexray_values() {
        let def = SensorCalibOverride::default();
        assert!(def.dcr_kcps.is_none() && def.dcr_temp_coeff_per_k.is_none());
        let ov = SensorCalibOverride {
            dcr_kcps: Some(140.88),
            dcr_temp_coeff_per_k: Some(0.0525),
            ..Default::default()
        };
        let eff_25c =
            ov.dcr_kcps.unwrap() * sipm_dcr_temp_scale(298.15, ov.dcr_temp_coeff_per_k.unwrap());
        let eff_m20c =
            ov.dcr_kcps.unwrap() * sipm_dcr_temp_scale(253.15, ov.dcr_temp_coeff_per_k.unwrap());
        assert!(eff_25c > 180.0 && eff_25c < 187.0);
        assert!(eff_m20c > 16.0 && eff_m20c < 18.5);
    }

    #[test]
    fn calibrated_n2014_pmt_hv_gain_scaling_matches_power_law() {
        assert!((pmt_hv_gain_scale(1000.0, 1000.0, 8.1063) - 1.0).abs() < 1e-12);
        assert!((pmt_hv_gain_scale(-950.0, 1000.0, 8.1063) - 0.95_f64.powf(8.1063)).abs() < 1e-12);
        let g_950 = 4.4643e6 * pmt_hv_gain_scale(950.0, 1000.0, 8.1063);
        assert!(
            (g_950 - 2.96e6).abs() < 0.08e6,
            "Expected ~2.96e6 at 950 V, got {g_950:.3e}"
        );
        let g_800 = 4.4643e6 * pmt_hv_gain_scale(800.0, 1000.0, 8.1063);
        assert!(
            (g_800 - 0.73e6).abs() < 0.05e6,
            "Expected ~0.73e6 at 800 V, got {g_800:.3e}"
        );
        // Low SiPM-range voltages do not collapse PMT gain to zero
        assert!((pmt_hv_gain_scale(40.7, 1000.0, 8.1063) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn analytical_compton_edge_backscatter_and_multiline_isotopes_match_nuclear_physics() {
        // Exact conservation E_C + E_bs == E and standard spectroscopic values
        for &e in &[59.54, 510.99895, 661.66, 1173.23, 1274.53, 1332.49, 1460.82] {
            let ec = compton_edge_kev(e);
            let ebs = backscatter_peak_kev(e);
            assert!((ec + ebs - e).abs() < 1e-10);
        }
        assert!((compton_edge_kev(510.99895) - 340.66597).abs() < 1e-3);
        assert!((compton_edge_kev(661.66) - 477.334).abs() < 0.02);
        assert!((backscatter_peak_kev(661.66) - 184.326).abs() < 0.02);

        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let cat = df_catalog::Catalog::load_from_dir(&root.join("library")).unwrap();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let sipm = cat.get("hamamatsu.s14160_3050hs").unwrap();
        let shape = CrystalShape::Box {
            half_x_mm: 1.5,
            half_y_mm: 1.5,
        };

        // Cs-137 emits both the 661.657 keV gamma and Ba K X-rays (K-alpha group at 32.06 keV)
        let tr_cs = run_lod0_source_transport(
            "gamma",
            661.66,
            Some("Cs-137"),
            5_000,
            20.0,
            shape.clone(),
            lyso,
            42,
        );
        assert_eq!(tr_cs.isotope.as_deref(), Some("Cs-137"));
        assert!(tr_cs
            .events
            .iter()
            .any(|e| (e.edep_kev - 661.657).abs() < 1e-3));
        assert!(tr_cs
            .events
            .iter()
            .any(|e| (e.edep_kev - 32.06).abs() < 1e-3));

        // Co-60 emits both 1173.23 keV and 1332.49 keV lines and generates markers
        let tr_co = run_lod0_source_transport(
            "gamma",
            1332.49,
            Some("Co-60"),
            4_000,
            20.0,
            shape.clone(),
            lyso,
            99,
        );
        let sen = run_sensor_response(
            &tr_co,
            lyso,
            sipm,
            0.45,
            40.7,
            293.15,
            SensorCalibOverride::default(),
            99,
        );
        let elec = run_lod0_electronics(&sen, 50.0, 150.0, 293.15, 3300.0, 99);
        let an = run_analysis(&tr_co, &sen, &elec, 64);
        assert!(an.energy_scale_kev_per_mv > 0.1);
        assert!(an.spectral_markers.iter().any(|m| m.kind == "compton-edge"));
        assert!(an.spectral_markers.iter().any(|m| m.kind == "backscatter"));
        assert_eq!(
            an.spectral_markers
                .iter()
                .filter(|m| m.kind == "photopeak")
                .count(),
            2
        );
    }

    #[test]
    fn shielded_transport_attenuates_by_one_pb_hvl_and_blocks_low_energy_xray() {
        let lib = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("library");
        let cat = df_catalog::Catalog::load_from_dir(&lib).unwrap();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let shape = CrystalShape::from_dims("box", 3.0, 3.0, 1.5);
        let unshielded = run_lod0_source_transport_shielded(
            "gamma",
            661.66,
            None,
            10_000,
            20.0,
            shape.clone(),
            lyso,
            &[],
            9.0,
            42,
        );
        let one_hvl = hvl_mm(ShieldMaterial::Pb, 661.66);
        let shielded = run_lod0_source_transport_shielded(
            "gamma",
            661.66,
            None,
            10_000,
            20.0,
            shape.clone(),
            lyso,
            &[ShieldLayer {
                material: ShieldMaterial::Pb,
                thickness_mm: one_hvl,
                aperture_mm: None,
            }],
            9.0,
            42,
        );
        assert_eq!(shielded.total_primaries, 10_000);
        let ratio = shielded.interacting_events as f64 / unshielded.interacting_events as f64;
        assert!(
            (0.45..0.55).contains(&ratio),
            "1 HVL Pb should halve interacting events, got ratio={ratio:.3}"
        );

        // 5 mm Pb blocks the Ba-K X-ray line of Cs-137 while transmitting ~56% of 662 keV.
        // Compare a narrow +-0.5 keV window around the X-ray line so 662 keV Compton continuum
        // across 25..40 keV does not mask the attenuation signal.
        let xr_kev = lookup_isotope("Cs-137")
            .unwrap()
            .lines
            .iter()
            .find(|l| l.energy_kev < 40.0)
            .unwrap()
            .energy_kev;
        let cs_unshielded = run_lod0_source_transport_shielded(
            "gamma",
            661.66,
            Some("Cs-137"),
            6_000,
            20.0,
            shape.clone(),
            lyso,
            &[],
            9.0,
            99,
        );
        let cs_shielded = run_lod0_source_transport_shielded(
            "gamma",
            661.66,
            Some("Cs-137"),
            6_000,
            20.0,
            shape.clone(),
            lyso,
            &[ShieldLayer {
                material: ShieldMaterial::Pb,
                thickness_mm: 5.0,
                aperture_mm: None,
            }],
            9.0,
            99,
        );
        let unshielded_xr = cs_unshielded
            .events
            .iter()
            .filter(|e| (e.edep_kev - xr_kev).abs() < 0.5)
            .count();
        let shielded_xr = cs_shielded
            .events
            .iter()
            .filter(|e| (e.edep_kev - xr_kev).abs() < 0.5)
            .count();
        assert!(
            unshielded_xr > 50,
            "unshielded Cs-137 should produce >50 Ba-K X-ray hits near {xr_kev:.2} keV (got {unshielded_xr})"
        );
        assert!(
            shielded_xr * 10 < unshielded_xr,
            "5 mm Pb must suppress {xr_kev:.2} keV Ba-K X-rays by >90% (unshielded={unshielded_xr}, shielded={shielded_xr})"
        );
        let unshielded_662 = cs_unshielded
            .events
            .iter()
            .filter(|e| e.edep_kev > 650.0)
            .count();
        let shielded_662 = cs_shielded
            .events
            .iter()
            .filter(|e| e.edep_kev > 650.0)
            .count();
        let peak_ratio = shielded_662 as f64 / unshielded_662.max(1) as f64;
        assert!(
            (0.45..0.68).contains(&peak_ratio),
            "5 mm Pb should transmit ~56% of 662 keV photopeak (got {peak_ratio:.3})"
        );
    }

    #[test]
    fn dual_isotope_mixture_cs137_plus_co60_produces_all_photopeaks_and_markers() {
        let cat = df_catalog::Catalog::load_from_dir(std::path::Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../library"
        )))
        .unwrap();
        let lyso = cat.get("scint.lyso_ce").unwrap();
        let pmt = cat.get("hamamatsu.r9880u_110").unwrap();
        let shape = CrystalShape::Box {
            half_x_mm: 10.0,
            half_y_mm: 10.0,
        };
        let mix = vec![
            IsotopeMixEntry {
                isotope: "Cs-137".to_string(),
                weight: 1.0,
            },
            IsotopeMixEntry {
                isotope: "Co-60".to_string(),
                weight: 1.0,
            },
        ];
        let tr = run_lod0_source_transport_mixed(
            "gamma",
            661.66,
            None,
            &mix,
            20_000,
            25.0,
            shape.clone(),
            lyso,
            &[],
            400.0,
            2026,
        );
        assert_eq!(tr.total_primaries, 20_000);
        assert_eq!(tr.isotope.as_deref(), Some("Cs-137+Co-60"));

        let n_662 = tr
            .events
            .iter()
            .filter(|e| (658.0..=665.0).contains(&e.edep_kev))
            .count();
        let n_1173 = tr
            .events
            .iter()
            .filter(|e| (1170.0..=1176.0).contains(&e.edep_kev))
            .count();
        let n_1332 = tr
            .events
            .iter()
            .filter(|e| (1329.0..=1336.0).contains(&e.edep_kev))
            .count();
        assert!(n_662 > 400, "missing Cs-137 662 keV photopeak ({n_662})");
        assert!(n_1173 > 150, "missing Co-60 1173 keV photopeak ({n_1173})");
        assert!(n_1332 > 120, "missing Co-60 1332 keV photopeak ({n_1332})");

        let sen = run_sensor_response(
            &tr,
            lyso,
            pmt,
            0.55,
            900.0,
            293.15,
            SensorCalibOverride::default(),
            2026,
        );
        let el = run_lod0_electronics(&sen, 30.0, 120.0, 293.15, 3300.0, 2026);
        let an = run_analysis(&tr, &sen, &el, 96);
        for expected_e in [661.66_f64, 1173.23, 1332.49] {
            assert!(
                an.spectral_markers
                    .iter()
                    .any(|m| (m.energy_kev - expected_e).abs() < 0.5),
                "missing spectral marker for {expected_e} keV"
            );
        }
    }
}

#[cfg(test)]
#[path = "tia_tests.rs"]
mod tia_tests;
