//! CV.4: event-wise cascade-summing Monte Carlo for a cylindrical HPGe (BEGe) crystal.
//!
//! One *event* is one nuclear decay; every gamma of the decay is followed through the same crystal and
//! the energies they leave in the **active** volume are added before the event is histogrammed (true
//! coincidence summing). Physics reused from LOD-0: the Klein-Nishina sampler
//! ([`crate::sample_compton_edep_kev`]), the Molière Rayleigh sampler ([`crate::RayleighSampler`]) and the
//! XCOM aluminium table of [`crate::shielding`]. Germanium cross sections are the repository's NIST XCOM
//! table (`library/semiconductors/hpge`); pair production = total - (coherent + Compton + photoelectric).
//!
//! Declared limitations (not tuned): electrons deposit locally, no K-fluorescence escape, no Doppler,
//! no X-rays / conversion electrons / beta particles, isotropic independent gamma directions, an infinite
//! aluminium end plate removing every photon that interacts in it (narrow beam), n+ layer fully dead.

use crate::shielding::{mass_attenuation_cm2_g, pchip_loglog};
use crate::{sample_compton_edep_kev, RayleighSampler};
use df_core::{Rng, ELECTRON_MASS_KEV};
use df_schema::ShieldMaterial;
use rayon::prelude::*;
use std::f64::consts::TAU;

const GE_XCOM_CSV: &str =
    include_str!("../../../library/semiconductors/hpge/tables/xcom_mass_attenuation.csv");
/// Ge density printed in the table header [g/cm3].
const GE_RHO: f64 = 5.323;
/// Photons below this energy are absorbed on the spot (no table below it is used).
const E_ABSORB_KEV: f64 = 15.0;
/// Fine histogram bin [keV]; the data bins are multiples of it.
pub const FINE_KEV: f64 = 0.5;
const FINE_MAX_KEV: f64 = 4000.0;
const BLOCK: u64 = 1_000_000;

/// Crystal, cryostat and source geometry [mm]. z = 0 is the crystal face away from the source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HpgeGeometry {
    pub radius_mm: f64,
    pub height_mm: f64,
    pub groove_r_in_mm: f64,
    pub groove_r_out_mm: f64,
    pub groove_depth_mm: f64,
    /// n+ full-charge-collection depth (dead layer) on the top, side and bottom-outside-groove faces.
    pub fccd_mm: f64,
    pub plate_mm: f64,
    pub gap_mm: f64,
    pub source_above_plate_mm: f64,
}

impl HpgeGeometry {
    /// CV.4 centre values (GEOMETRY_ADDENDUM.md).
    pub fn gd00b_centre() -> Self {
        Self {
            radius_mm: 73.96 / 2.0,
            height_mm: 29.46,
            groove_r_in_mm: 7.5,
            groove_r_out_mm: 10.5,
            groove_depth_mm: 2.0,
            fccd_mm: 1.04,
            plate_mm: 1.5,
            gap_mm: 5.0,
            source_above_plate_mm: 41.0,
        }
    }

    fn in_hull(&self, p: &[f64; 3]) -> bool {
        p[2] >= 0.0
            && p[2] <= self.height_mm
            && p[0] * p[0] + p[1] * p[1] <= self.radius_mm * self.radius_mm
    }

    fn in_groove(&self, p: &[f64; 3]) -> bool {
        let r2 = p[0] * p[0] + p[1] * p[1];
        p[2] < self.groove_depth_mm
            && r2 >= self.groove_r_in_mm * self.groove_r_in_mm
            && r2 <= self.groove_r_out_mm * self.groove_r_out_mm
    }

    /// Inside the crystal (hull minus groove) and deeper than the n+ depth from every n+ face.
    fn is_active(&self, p: &[f64; 3]) -> bool {
        if !self.in_hull(p) || self.in_groove(p) {
            return false;
        }
        let f = self.fccd_mm;
        let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
        p[2] <= self.height_mm - f
            && r <= self.radius_mm - f
            && !(p[2] < f && r > self.groove_r_out_mm)
    }

    /// Active / crystal volume (hull minus groove), deterministic (r, z) midpoint integration.
    pub fn active_volume_fraction(&self) -> f64 {
        let (nr, nz) = (3000usize, 3000usize);
        let (mut act, mut tot) = (0.0, 0.0);
        for i in 0..nr {
            let r = (i as f64 + 0.5) / nr as f64 * self.radius_mm;
            for j in 0..nz {
                let z = (j as f64 + 0.5) / nz as f64 * self.height_mm;
                let p = [r, 0.0, z];
                if self.in_groove(&p) {
                    continue;
                }
                tot += r;
                if self.is_active(&p) {
                    act += r;
                }
            }
        }
        act / tot
    }
}

/// Germanium partial attenuation [1/cm]: log-log PCHIP of the XCOM table onto a fine log grid.
#[derive(Debug, Clone)]
struct GeXs {
    ln_lo: f64,
    inv_step: f64,
    /// Rayleigh, Compton, photoelectric, pair \[1/cm\].
    mu: Vec<[f64; 4]>,
}

impl GeXs {
    fn new() -> Self {
        let mut rows: Vec<[f64; 5]> = Vec::new();
        for line in GE_XCOM_CSV.lines() {
            if line.starts_with('#') || line.starts_with("energy") || line.trim().is_empty() {
                continue;
            }
            let v: Vec<f64> = line
                .split(',')
                .filter_map(|t| t.trim().parse().ok())
                .collect();
            if v.len() == 5 && v[0] >= E_ABSORB_KEV {
                rows.push([v[0], v[1], v[2], v[3], v[4]]);
            }
        }
        let series = |k: usize| -> Vec<(f64, f64)> { rows.iter().map(|r| (r[0], r[k])).collect() };
        let (ra, co, pe, tot) = (series(1), series(2), series(3), series(4));
        let (e_lo, e_hi) = (rows[0][0], rows[rows.len() - 1][0]);
        let n = 4096usize;
        let step = (e_hi / e_lo).ln() / (n - 1) as f64;
        let mut mu = Vec::with_capacity(n);
        for i in 0..n {
            let e = e_lo * (step * i as f64).exp();
            let (r, c, p, t) = (
                pchip_loglog(&ra, e),
                pchip_loglog(&co, e),
                pchip_loglog(&pe, e),
                pchip_loglog(&tot, e),
            );
            let pair = if e > 2.0 * ELECTRON_MASS_KEV {
                (t - r - c - p).max(0.0)
            } else {
                0.0
            };
            mu.push([r * GE_RHO, c * GE_RHO, p * GE_RHO, pair * GE_RHO]);
        }
        Self {
            ln_lo: e_lo.ln(),
            inv_step: 1.0 / step,
            mu,
        }
    }

    fn at(&self, e_kev: f64) -> [f64; 4] {
        let t = ((e_kev.ln() - self.ln_lo) * self.inv_step).clamp(0.0, (self.mu.len() - 1) as f64);
        let i = (t.floor() as usize).min(self.mu.len() - 2);
        let f = t - i as f64;
        let (a, b) = (self.mu[i], self.mu[i + 1]);
        [0, 1, 2, 3].map(|k| a[k] + f * (b[k] - a[k]))
    }
}

/// Energy bookkeeping of one event [keV]. `active + dead + escaped + plate + missed` = emitted energy.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Ledger {
    pub active: f64,
    pub dead: f64,
    pub escaped: f64,
    pub plate: f64,
    pub missed: f64,
    /// At least one real photon interaction occurred inside the crystal.
    pub interacted: bool,
}

impl Ledger {
    pub fn total(&self) -> f64 {
        self.active + self.dead + self.escaped + self.plate + self.missed
    }
}

/// One decay branch: the gammas emitted together and the probability per Th-228 decay.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub label: String,
    pub gammas_kev: Vec<f64>,
    /// Probability of this outcome per Th-228 decay (includes the Tl-208 branch where relevant).
    pub per_th228_decay: f64,
}

#[derive(Debug, Clone)]
pub struct HpgeModel {
    pub geom: HpgeGeometry,
    xs: GeXs,
    rayleigh: RayleighSampler,
    al_rho: f64,
    al_mu_per_mm: Vec<(f64, f64)>,
}

fn rotate(dir: [f64; 3], cos_t: f64, phi: f64) -> [f64; 3] {
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    let (sp, cp) = phi.sin_cos();
    let (ux, uy, uz) = (dir[0], dir[1], dir[2]);
    let d = if uz.abs() > 0.999_999 {
        [sin_t * cp, sin_t * sp, cos_t * uz.signum()]
    } else {
        let q = (1.0 - uz * uz).sqrt();
        [
            sin_t * (ux * uz * cp - uy * sp) / q + ux * cos_t,
            sin_t * (uy * uz * cp + ux * sp) / q + uy * cos_t,
            -sin_t * cp * q + uz * cos_t,
        ]
    };
    let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    [d[0] / n, d[1] / n, d[2] / n]
}

fn isotropic(rng: &mut Rng) -> [f64; 3] {
    let c = 2.0 * rng.next_f64() - 1.0;
    let s = (1.0 - c * c).sqrt();
    let phi = TAU * rng.next_f64();
    [s * phi.cos(), s * phi.sin(), c]
}

impl HpgeModel {
    /// `primary_energies_kev`: energies whose aluminium attenuation is cached.
    pub fn new(geom: HpgeGeometry, primary_energies_kev: &[f64]) -> Self {
        let al_rho = ShieldMaterial::Al.density_g_cm3();
        let al_mu_per_mm = primary_energies_kev
            .iter()
            .map(|&e| {
                (
                    e,
                    mass_attenuation_cm2_g(ShieldMaterial::Al, e) * al_rho / 10.0,
                )
            })
            .collect();
        Self {
            geom,
            xs: GeXs::new(),
            rayleigh: RayleighSampler::new(&[(32, 1.0)]).expect("Ge has a tabulated atomic mass"),
            al_rho,
            al_mu_per_mm,
        }
    }

    /// Al linear attenuation [1/mm] (cached for the primary energies).
    pub fn al_mu_per_mm(&self, e_kev: f64) -> f64 {
        self.al_mu_per_mm
            .iter()
            .find(|(e, _)| *e == e_kev)
            .map(|p| p.1)
            .unwrap_or_else(|| {
                mass_attenuation_cm2_g(ShieldMaterial::Al, e_kev) * self.al_rho / 10.0
            })
    }

    /// Ge total linear attenuation [1/cm] (all four processes).
    pub fn ge_mu_total_per_cm(&self, e_kev: f64) -> f64 {
        self.xs.at(e_kev).iter().sum()
    }

    /// Follow every gamma of one decay and add up the active-volume deposits.
    pub fn simulate_event(&self, rng: &mut Rng, gammas_kev: &[f64]) -> Ledger {
        let mut led = Ledger::default();
        for &e in gammas_kev {
            self.emit_gamma(rng, e, &mut led);
        }
        led
    }

    fn emit_gamma(&self, rng: &mut Rng, e: f64, led: &mut Ledger) {
        let cz = 2.0 * rng.next_f64() - 1.0;
        if cz >= 0.0 {
            led.missed += e;
            return;
        }
        let c = -cz;
        let g = &self.geom;
        let h_top = g.gap_mm + g.plate_mm + g.source_above_plate_mm;
        let sin = (1.0 - c * c).max(0.0).sqrt();
        let r = h_top * sin / c;
        if r >= g.radius_mm {
            led.missed += e;
            return;
        }
        if g.plate_mm > 0.0 && rng.next_f64() >= (-self.al_mu_per_mm(e) * g.plate_mm / c).exp() {
            led.plate += e;
            return;
        }
        let phi = TAU * rng.next_f64();
        let (sp, cp) = phi.sin_cos();
        self.track(
            rng,
            [r * cp, r * sp, g.height_mm],
            [sin * cp, sin * sp, -c],
            e,
            led,
        );
    }

    fn deposit(&self, led: &mut Ledger, p: &[f64; 3], e: f64) {
        if self.geom.is_active(p) {
            led.active += e;
        } else {
            led.dead += e;
        }
    }

    /// Follow a photon (and any annihilation photons) from the crystal surface until it is absorbed or leaves.
    pub fn track(&self, rng: &mut Rng, pos: [f64; 3], dir: [f64; 3], e: f64, led: &mut Ledger) {
        let mut stack = [([0.0f64; 3], [0.0f64; 3], 0.0f64); 4];
        stack[0] = (pos, dir, e);
        let mut n = 1usize;
        while n > 0 {
            n -= 1;
            let (mut p, mut d, mut e) = stack[n];
            loop {
                if e < E_ABSORB_KEV {
                    self.deposit(led, &p, e);
                    break;
                }
                let mu = self.xs.at(e);
                let mt: f64 = mu.iter().sum();
                let s_mm = -rng.next_f64().ln() / mt * 10.0;
                p = [p[0] + d[0] * s_mm, p[1] + d[1] * s_mm, p[2] + d[2] * s_mm];
                if !self.geom.in_hull(&p) {
                    led.escaped += e;
                    break;
                }
                if self.geom.in_groove(&p) {
                    continue; // null collision (uniform majorant over the hull)
                }
                led.interacted = true;
                let u = rng.next_f64() * mt;
                if u < mu[0] {
                    let c = self.rayleigh.sample_cos(rng, e);
                    d = rotate(d, c, TAU * rng.next_f64());
                } else if u < mu[0] + mu[1] {
                    let ed = sample_compton_edep_kev(rng, e);
                    let e2 = e - ed;
                    if e2 <= 0.0 {
                        self.deposit(led, &p, e);
                        break;
                    }
                    self.deposit(led, &p, ed);
                    let c = (1.0 - ELECTRON_MASS_KEV * (1.0 / e2 - 1.0 / e)).clamp(-1.0, 1.0);
                    d = rotate(d, c, TAU * rng.next_f64());
                    e = e2;
                } else if u < mu[0] + mu[1] + mu[2] {
                    self.deposit(led, &p, e);
                    break;
                } else {
                    self.deposit(led, &p, e - 2.0 * ELECTRON_MASS_KEV);
                    let a = isotropic(rng);
                    stack[n] = (p, a, ELECTRON_MASS_KEV);
                    stack[n + 1] = (p, [-a[0], -a[1], -a[2]], ELECTRON_MASS_KEV);
                    n += 2;
                    break;
                }
            }
        }
    }

    /// Fraction of normally incident pencil-beam photons (entering the top face at radius `r_mm`) that
    /// interact at least once in the crystal, and its binomial sigma.
    pub fn pencil_interaction_fraction(
        &self,
        e_kev: f64,
        r_mm: f64,
        n: u64,
        seed: u64,
    ) -> (f64, f64) {
        let mut rng = Rng::new(seed);
        let mut k = 0u64;
        for _ in 0..n {
            let mut led = Ledger::default();
            self.track(
                &mut rng,
                [r_mm, 0.0, self.geom.height_mm],
                [0.0, 0.0, -1.0],
                e_kev,
                &mut led,
            );
            k += led.interacted as u64;
        }
        let p = k as f64 / n as f64;
        (p, (p * (1.0 - p) / n as f64).sqrt())
    }

    /// Run `events_per_outcome` events of every outcome (fixed-size blocks with their own RNG streams;
    /// integer sums, so the result does not depend on the thread count).
    pub fn run_outcomes(
        &self,
        outcomes: &[Outcome],
        events_per_outcome: u64,
        seed: u64,
    ) -> Spectrum {
        let nbins = (FINE_MAX_KEV / FINE_KEV) as usize;
        let mut results = Vec::with_capacity(outcomes.len());
        for (oi, o) in outcomes.iter().enumerate() {
            let mut counts = vec![0u64; nbins];
            if !o.gammas_kev.is_empty() {
                let blocks = events_per_outcome.div_ceil(BLOCK);
                let parts: Vec<Vec<u64>> = (0..blocks)
                    .into_par_iter()
                    .map(|b| {
                        let m = BLOCK.min(events_per_outcome - b * BLOCK);
                        let mut rng = Rng::stream(seed, ((oi as u64) << 32) | b);
                        let mut c = vec![0u64; nbins];
                        for _ in 0..m {
                            let led = self.simulate_event(&mut rng, &o.gammas_kev);
                            if led.active > 0.0 {
                                let k = (led.active / FINE_KEV) as usize;
                                if k < nbins {
                                    c[k] += 1;
                                }
                            }
                        }
                        c
                    })
                    .collect();
                for part in &parts {
                    for (a, b) in counts.iter_mut().zip(part) {
                        *a += b;
                    }
                }
            }
            let weight = o.per_th228_decay / events_per_outcome as f64;
            results.push(OutcomeResult {
                outcome: o.clone(),
                weight,
                counts,
            });
        }
        Spectrum { results }
    }
}

#[derive(Debug, Clone)]
pub struct OutcomeResult {
    pub outcome: Outcome,
    /// Weight of one counted event [counts per Th-228 decay].
    pub weight: f64,
    pub counts: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct Spectrum {
    pub results: Vec<OutcomeResult>,
}

impl Spectrum {
    /// Expected counts per Th-228 decay and Poisson variance on the data bins `[lo_i, hi_i)`.
    pub fn rebin(&self, lo: &[f64], hi: &[f64]) -> Result<(Vec<f64>, Vec<f64>), String> {
        let mut mean = vec![0.0; lo.len()];
        let mut var = vec![0.0; lo.len()];
        for (i, (&a, &b)) in lo.iter().zip(hi).enumerate() {
            let (ka, kb) = (a / FINE_KEV, b / FINE_KEV);
            if (ka - ka.round()).abs() > 1e-9 || (kb - kb.round()).abs() > 1e-9 {
                return Err(format!(
                    "bin edge [{a}, {b}) is not a multiple of {FINE_KEV} keV"
                ));
            }
            let (ka, kb) = (
                ka.round() as usize,
                (kb.round() as usize).min(self.fine_len()),
            );
            for r in &self.results {
                let n: u64 = r.counts[ka.min(kb)..kb].iter().sum();
                mean[i] += r.weight * n as f64;
                var[i] += r.weight * r.weight * n as f64;
            }
        }
        Ok((mean, var))
    }

    fn fine_len(&self) -> usize {
        self.results.first().map_or(0, |r| r.counts.len())
    }

    /// Weighted counts of outcome `idx` in the fine bin containing `e_kev`, and its variance.
    pub fn outcome_fine_bin(&self, idx: usize, e_kev: f64) -> (f64, f64) {
        let r = &self.results[idx];
        let n = r.counts[(e_kev / FINE_KEV) as usize] as f64;
        (r.weight * n, r.weight * r.weight * n)
    }
}

fn line_intensity(lines: &[serde_json::Value], nuclide: &str, e: f64) -> Result<f64, String> {
    lines
        .iter()
        .find(|l| {
            l["nuclide"] == nuclide && l["e_kev"].as_f64().is_some_and(|x| (x - e).abs() < 1e-6)
        })
        .and_then(|l| l["i_pct"].as_f64())
        .map(|i| i / 100.0)
        .ok_or_else(|| format!("{nuclide} {e} keV missing from the nuclear data"))
}

/// Th-228 chain outcomes per Th-228 decay from the locked `nuclear_data_th228.json` text.
/// `cascade = false` emits every Tl-208 line as its own single-gamma event (same intensities).
pub fn th228_outcomes(
    json: &str,
    tl208_branch: f64,
    cascade: bool,
) -> Result<Vec<Outcome>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let lines = v["lines"].as_array().ok_or("lines missing")?;
    let i = |n: &str, e: f64| line_intensity(lines, n, e);
    let mut out = vec![
        Outcome {
            label: "Pb-212 238.632".into(),
            gammas_kev: vec![238.632],
            per_th228_decay: i("Pb-212", 238.632)?,
        },
        Outcome {
            label: "Ra-224 240.986".into(),
            gammas_kev: vec![240.986],
            per_th228_decay: i("Ra-224", 240.986)?,
        },
        Outcome {
            label: "Bi-212 727.33".into(),
            gammas_kev: vec![727.33],
            per_th228_decay: i("Bi-212", 727.33)?,
        },
        Outcome {
            label: "Bi-212 1620.74".into(),
            gammas_kev: vec![1620.74],
            per_th228_decay: i("Bi-212", 1620.74)?,
        },
    ];
    let (i277, i511, i583, i860, i2614) = (
        i("Tl-208", 277.37)?,
        i("Tl-208", 510.7)?,
        i("Tl-208", 583.187)?,
        i("Tl-208", 860.56)?,
        i("Tl-208", 2614.511)?,
    );
    if cascade {
        // feeding derived from the listed intensities only (see nuclear_data_th228.json)
        let to_3708 = i511;
        let to_3475_277 = i277;
        let to_3475_860 = i860;
        let to_3197 = i583 - i277 - i511;
        let to_2614 = i2614 - i583 - i860;
        let none = 1.0 - (to_3708 + to_3475_277 + to_3475_860 + to_3197 + to_2614);
        if to_3197 < 0.0 || to_2614 < 0.0 || none < -1e-12 {
            return Err("inconsistent Tl-208 intensities".into());
        }
        let k = tl208_branch;
        for (label, g, p) in [
            (
                "Tl-208 3708>3197>2614",
                vec![510.7, 583.187, 2614.511],
                to_3708,
            ),
            (
                "Tl-208 3475>3197>2614",
                vec![277.37, 583.187, 2614.511],
                to_3475_277,
            ),
            ("Tl-208 3475>2614", vec![860.56, 2614.511], to_3475_860),
            ("Tl-208 3197>2614", vec![583.187, 2614.511], to_3197),
            ("Tl-208 2614", vec![2614.511], to_2614),
        ] {
            out.push(Outcome {
                label: label.into(),
                gammas_kev: g,
                per_th228_decay: k * p,
            });
        }
    } else {
        for (e, p) in [
            (510.7, i511),
            (277.37, i277),
            (583.187, i583),
            (860.56, i860),
            (2614.511, i2614),
        ] {
            out.push(Outcome {
                label: format!("Tl-208 {e} (solo)"),
                gammas_kev: vec![e],
                per_th228_decay: tl208_branch * p,
            });
        }
    }
    Ok(out)
}

/// Net area of the peak containing `line_kev` on data bins: window = k-2..k+2, side bands = k-4..k-3 and
/// k+3..k+4, linear baseline through the side-band densities (R3 / EK CV.4). Linear in the bin contents,
/// so the coefficients also give the variance.
#[derive(Debug, Clone, PartialEq)]
pub struct PeakWindow {
    pub bin: usize,
    /// (bin index, coefficient a_j) with net = sum a_j D_j.
    pub coeffs: Vec<(usize, f64)>,
    /// Window bins (for the background-run share of the subtraction).
    pub window: Vec<usize>,
}

pub fn peak_window(lo: &[f64], hi: &[f64], line_kev: f64) -> Option<PeakWindow> {
    let k = lo
        .iter()
        .zip(hi)
        .position(|(&a, &b)| line_kev >= a && line_kev < b)?;
    if k < 4 || k + 4 >= lo.len() {
        return None;
    }
    let w = |j: usize| hi[j] - lo[j];
    let win: Vec<usize> = (k - 2..=k + 2).collect();
    let (l_bins, h_bins): (Vec<usize>, Vec<usize>) =
        ((k - 4..=k - 3).collect(), (k + 3..=k + 4).collect());
    let (wl, wh): (f64, f64) = (
        l_bins.iter().map(|&j| w(j)).sum(),
        h_bins.iter().map(|&j| w(j)).sum(),
    );
    let xl = 0.5 * (lo[k - 4] + hi[k - 3]);
    let xh = 0.5 * (lo[k + 3] + hi[k + 4]);
    let (mut sl, mut sh) = (0.0, 0.0);
    for &i in &win {
        let t = (0.5 * (lo[i] + hi[i]) - xl) / (xh - xl);
        sl += w(i) * (1.0 - t);
        sh += w(i) * t;
    }
    let mut coeffs: Vec<(usize, f64)> = win.iter().map(|&j| (j, 1.0)).collect();
    coeffs.extend(l_bins.iter().map(|&j| (j, -sl / wl)));
    coeffs.extend(h_bins.iter().map(|&j| (j, -sh / wh)));
    Some(PeakWindow {
        bin: k,
        coeffs,
        window: win,
    })
}

impl PeakWindow {
    /// (net, variance) from bin contents `d` and their variances.
    pub fn net(&self, d: &[f64], var: &[f64]) -> (f64, f64) {
        let net = self.coeffs.iter().map(|&(j, a)| a * d[j]).sum();
        let v = self.coeffs.iter().map(|&(j, a)| a * a * var[j]).sum();
        (net, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NUC: &str = include_str!("../../../validation/r3/nuclear_data_th228.json");

    fn model() -> HpgeModel {
        HpgeModel::new(
            HpgeGeometry::gd00b_centre(),
            &[238.632, 583.187, 860.56, 2614.511],
        )
    }

    #[test]
    fn active_volume_fraction_matches_epjc_table_9() {
        let f = HpgeGeometry::gd00b_centre().active_volume_fraction();
        assert!((f - 0.880).abs() < 0.005, "active fraction {f}");
    }

    #[test]
    fn energy_is_conserved_event_by_event() {
        let m = model();
        let outs = th228_outcomes(NUC, 0.3594, true).unwrap();
        let mut rng = Rng::new(7);
        let mut checked = 0;
        for o in &outs {
            for _ in 0..30_000 {
                let led = m.simulate_event(&mut rng, &o.gammas_kev);
                let emitted: f64 = o.gammas_kev.iter().sum();
                assert!(
                    (led.total() - emitted).abs() < 1e-6,
                    "{}: {led:?} vs {emitted}",
                    o.label
                );
                assert!(led.active >= 0.0 && led.dead >= 0.0 && led.escaped >= -1e-9);
                checked += 1;
            }
        }
        assert!(checked > 100_000);
    }

    #[test]
    fn single_gamma_limit_reproduces_beer_lambert_in_ge() {
        // NIST XCOM total (with coherent) at tabulated energies: 300 keV, 1 MeV, 2 MeV (pair included).
        let m = model();
        for (e, mu_rho) in [(300.0, 0.1131), (1000.0, 0.05727), (2000.0, 0.04086)] {
            let expect = 1.0 - (-mu_rho * GE_RHO * m.geom.height_mm / 10.0).exp();
            let (p, s) = m.pencil_interaction_fraction(e, 20.0, 300_000, 11);
            assert!(
                (p - expect).abs() < 5.0 * s + 2e-4,
                "{e} keV: MC {p} vs {expect} (sigma {s})"
            );
        }
    }

    #[test]
    fn aluminium_plate_attenuation_matches_nist() {
        let m = model();
        for (e, mu_rho) in [(300.0, 0.1042), (1000.0, 0.06146)] {
            let mu = m.al_mu_per_mm(e) * 10.0 / m.al_rho;
            assert!(
                (mu - mu_rho).abs() / mu_rho < 0.01,
                "{e} keV: {mu} vs {mu_rho}"
            );
        }
    }

    #[test]
    fn cascade_off_equals_single_line_efficiency() {
        let m = model();
        let n = 300_000;
        let off = th228_outcomes(NUC, 0.3594, false).unwrap();
        let spec = m.run_outcomes(&off, n, 21);
        for (idx, o) in off.iter().enumerate() {
            let e = o.gammas_kev.first().copied().unwrap();
            if ![238.632, 240.986, 583.187, 860.56, 2614.511].contains(&e) {
                continue;
            }
            let single = [Outcome {
                label: "mono".into(),
                gammas_kev: vec![e],
                per_th228_decay: 1.0,
            }];
            let mono = m.run_outcomes(&single, n, 99);
            let (a, va) = spec.outcome_fine_bin(idx, e);
            let (b, vb) = mono.outcome_fine_bin(0, e);
            let eff_off = a / o.per_th228_decay;
            let eff_mono = b;
            let sig = (va / o.per_th228_decay.powi(2) + vb).sqrt();
            assert!(eff_mono > 1e-4, "{e} keV: no peak");
            assert!(
                (eff_off - eff_mono).abs() < 5.0 * sig,
                "{e} keV: off {eff_off} vs single {eff_mono} (sigma {sig})"
            );
        }
    }

    #[test]
    fn derived_tl208_feeding_reproduces_listed_intensities() {
        let outs = th228_outcomes(NUC, 0.3594, true).unwrap();
        let tl: Vec<&Outcome> = outs
            .iter()
            .filter(|o| o.label.starts_with("Tl-208"))
            .collect();
        let inten = |e: f64| {
            tl.iter()
                .map(|o| {
                    o.gammas_kev.iter().filter(|&&g| g == e).count() as f64 * o.per_th228_decay
                        / 0.3594
                })
                .sum::<f64>()
        };
        for (e, i) in [
            (583.187, 0.85),
            (860.56, 0.125),
            (2614.511, 0.9979),
            (277.37, 0.066),
            (510.7, 0.226),
        ] {
            assert!((inten(e) - i).abs() < 1e-12, "{e}: {} vs {i}", inten(e));
        }
    }

    #[test]
    fn cascade_on_changes_peaks_in_the_expected_direction() {
        // 277.37 + 583.187 = 860.557: the sum peak appears only with the cascade on.
        let m = model();
        let on = th228_outcomes(NUC, 0.3594, true).unwrap();
        let spec = m.run_outcomes(&on, 400_000, 5);
        let idx = on
            .iter()
            .position(|o| o.label == "Tl-208 3475>3197>2614")
            .unwrap();
        let (sum_bin, _) = spec.outcome_fine_bin(idx, 860.557);
        assert!(sum_bin > 0.0, "no 277+583 sum peak with the cascade on");
    }

    #[test]
    fn peak_window_recovers_a_linear_baseline_exactly() {
        let lo: Vec<f64> = (0..40).map(|i| 8.0 * i as f64).collect();
        let hi: Vec<f64> = lo.iter().map(|x| x + 8.0).collect();
        let d: Vec<f64> = lo
            .iter()
            .zip(&hi)
            .map(|(a, b)| (0.5 * (a + b)) * 0.3 + 5.0)
            .map(|y| y * 8.0)
            .collect();
        let pw = peak_window(&lo, &hi, 163.0).unwrap();
        let (net, _) = pw.net(&d, &vec![1.0; 40]);
        assert!(net.abs() < 1e-9, "baseline leaks {net}");
        let mut d2 = d.clone();
        d2[pw.bin] += 100.0;
        assert!((pw.net(&d2, &vec![1.0; 40]).0 - 100.0).abs() < 1e-9);
    }
}
