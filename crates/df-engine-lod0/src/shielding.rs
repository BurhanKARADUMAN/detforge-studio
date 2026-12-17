//! Narrow-beam photon attenuation through absorber / collimator stacks.
//!
//! Mass attenuation coefficients mu/rho(E) \[cm^2/g\] (total, with coherent scattering) are
//! tabulated from NIST XCOM (Berger et al., NIST Standard Reference Database 8) and
//! Hubbell & Seltzer (NISTIR 5632). Absorption edges are encoded as duplicated energies
//! (value just below / just above the edge). Interpolation is log-log within a segment.
//!
//! Transmission follows Beer-Lambert, I/I0 = exp(-mu x), i.e. uncollided (narrow-beam)
//! photons only; build-up from scattered photons is not included. Narrow-beam transmission
//! is therefore a lower bound on the photon flux behind a thick broad-beam shield (it
//! overestimates shielding of background and underestimates scattered signal).
//!
//! Validation: benchmark `g_shielding_narrow_beam` (`validation/benchmarks/`) compares the
//! tables against NIST SRD 126 pages (SHA-256 in `nist_mu_rho.csv`).

use df_schema::{lookup_isotope, ShieldLayer, ShieldMaterial};
use serde::{Deserialize, Serialize};

/// (energy keV, mu/rho cm^2/g)
type XcomTable = &'static [(f64, f64)];

const PB_XCOM: XcomTable = &[
    (10.0, 130.6),
    (13.035, 66.0),
    (13.035, 153.0),
    (15.0, 111.6),
    (15.861, 98.0),
    (15.861, 135.0),
    (20.0, 86.36),
    (30.0, 30.32),
    (40.0, 14.36),
    (50.0, 8.041),
    (60.0, 5.021),
    (80.0, 2.419),
    (88.004, 1.910),
    (88.004, 7.683),
    (100.0, 5.549),
    (150.0, 2.014),
    (200.0, 0.9985),
    (300.0, 0.4031),
    (400.0, 0.2323),
    (500.0, 0.1614),
    (600.0, 0.1248),
    (800.0, 0.08870),
    (1000.0, 0.07102),
    (1250.0, 0.05876),
    (1500.0, 0.05222),
    (2000.0, 0.04606),
    (3000.0, 0.04234),
    (4000.0, 0.04197),
    (5000.0, 0.04272),
    (10000.0, 0.04972),
];

const W_XCOM: XcomTable = &[
    (10.0, 96.91),
    (10.207, 92.0),
    (10.207, 233.0),
    (12.1, 150.0),
    (12.1, 200.0),
    (15.0, 138.9),
    (20.0, 65.73),
    (30.0, 22.73),
    (40.0, 10.67),
    (50.0, 5.949),
    (60.0, 3.713),
    (69.525, 2.552),
    (69.525, 11.23),
    (80.0, 7.810),
    (100.0, 4.438),
    (150.0, 1.581),
    (200.0, 0.7844),
    (300.0, 0.3238),
    (400.0, 0.1925),
    (500.0, 0.1378),
    (600.0, 0.1093),
    (800.0, 0.08066),
    (1000.0, 0.06618),
    (1250.0, 0.05577),
    (1500.0, 0.05000),
    (2000.0, 0.04433),
    (3000.0, 0.04075),
    (4000.0, 0.04038),
    (5000.0, 0.04103),
    (10000.0, 0.04747),
];

const CU_XCOM: XcomTable = &[
    (10.0, 215.9),
    (15.0, 74.05),
    (20.0, 33.79),
    (30.0, 10.92),
    (40.0, 4.862),
    (50.0, 2.613),
    (60.0, 1.593),
    (80.0, 0.7630),
    (100.0, 0.4584),
    (150.0, 0.2217),
    (200.0, 0.1559),
    (300.0, 0.1119),
    (400.0, 0.09413),
    (500.0, 0.08362),
    (600.0, 0.07625),
    (800.0, 0.06605),
    (1000.0, 0.05901),
    (1250.0, 0.05271),
    (1500.0, 0.04803),
    (2000.0, 0.04205),
    (3000.0, 0.03599),
    (4000.0, 0.03318),
    (5000.0, 0.03177),
    (10000.0, 0.03062),
];

const AL_XCOM: XcomTable = &[
    (10.0, 26.21),
    (15.0, 7.955),
    (20.0, 3.441),
    (30.0, 1.128),
    (40.0, 0.5685),
    (50.0, 0.3681),
    (60.0, 0.2778),
    (80.0, 0.2018),
    (100.0, 0.1704),
    (150.0, 0.1378),
    (200.0, 0.1223),
    (300.0, 0.1042),
    (400.0, 0.09276),
    (500.0, 0.08445),
    (600.0, 0.07802),
    (800.0, 0.06841),
    (1000.0, 0.06146),
    (1250.0, 0.05496),
    (1500.0, 0.05006),
    (2000.0, 0.04324),
    (3000.0, 0.03541),
    (4000.0, 0.03106),
    (5000.0, 0.02836),
    (10000.0, 0.02318),
];

const FE_XCOM: XcomTable = &[
    (10.0, 170.6),
    (15.0, 57.08),
    (20.0, 25.68),
    (30.0, 8.176),
    (40.0, 3.629),
    (50.0, 1.958),
    (60.0, 1.205),
    (80.0, 0.5952),
    (100.0, 0.3717),
    (150.0, 0.1964),
    (200.0, 0.1460),
    (300.0, 0.1099),
    (400.0, 0.09400),
    (500.0, 0.08414),
    (600.0, 0.07704),
    (800.0, 0.06699),
    (1000.0, 0.05995),
    (1250.0, 0.05350),
    (1500.0, 0.04883),
    (2000.0, 0.04265),
    (3000.0, 0.03621),
    (4000.0, 0.03312),
    (5000.0, 0.03146),
    (10000.0, 0.02994),
];

const HDPE_XCOM: XcomTable = &[
    (10.0, 2.101),
    (15.0, 0.7997),
    (20.0, 0.4723),
    (30.0, 0.2949),
    (40.0, 0.2517),
    (50.0, 0.2325),
    (60.0, 0.2212),
    (80.0, 0.2059),
    (100.0, 0.1945),
    (150.0, 0.1745),
    (200.0, 0.1598),
    (300.0, 0.1392),
    (400.0, 0.1246),
    (500.0, 0.1138),
    (600.0, 0.1053),
    (800.0, 0.09243),
    (1000.0, 0.08307),
    (1250.0, 0.07432),
    (1500.0, 0.06758),
    (2000.0, 0.05800),
    (3000.0, 0.04646),
    (4000.0, 0.03964),
    (5000.0, 0.03512),
    (10000.0, 0.02475),
];

const WATER_XCOM: XcomTable = &[
    (10.0, 5.329),
    (15.0, 1.673),
    (20.0, 0.8096),
    (30.0, 0.3756),
    (40.0, 0.2683),
    (50.0, 0.2269),
    (60.0, 0.2059),
    (80.0, 0.1837),
    (100.0, 0.1707),
    (150.0, 0.1505),
    (200.0, 0.1370),
    (300.0, 0.1186),
    (400.0, 0.1061),
    (500.0, 0.09687),
    (600.0, 0.08956),
    (800.0, 0.07865),
    (1000.0, 0.07072),
    (1250.0, 0.06323),
    (1500.0, 0.05754),
    (2000.0, 0.04942),
    (3000.0, 0.03969),
    (4000.0, 0.03403),
    (5000.0, 0.03031),
    (10000.0, 0.02219),
];

/// NIST SRD 126 "Concrete, Ordinary" (2.3 g/cm3). Values before regression came from an
/// unidentified composition and were 5-32% high (benchmark g).
const CONCRETE_XCOM: XcomTable = &[
    (10.0, 20.45),
    (15.0, 6.351),
    (20.0, 2.806),
    (30.0, 0.9601),
    (40.0, 0.5058),
    (50.0, 0.3412),
    (60.0, 0.2660),
    (80.0, 0.2014),
    (100.0, 0.1738),
    (150.0, 0.1436),
    (200.0, 0.1282),
    (300.0, 0.1097),
    (400.0, 0.09783),
    (500.0, 0.08915),
    (600.0, 0.08236),
    (800.0, 0.07227),
    (1000.0, 0.06495),
    (1250.0, 0.05807),
    (1500.0, 0.05288),
    (2000.0, 0.04557),
    (3000.0, 0.03701),
    (4000.0, 0.03217),
    (5000.0, 0.02908),
    (10000.0, 0.02278),
];

fn xcom_table(material: ShieldMaterial) -> XcomTable {
    match material {
        ShieldMaterial::Pb => PB_XCOM,
        ShieldMaterial::W => W_XCOM,
        ShieldMaterial::Cu => CU_XCOM,
        ShieldMaterial::Al => AL_XCOM,
        ShieldMaterial::Fe => FE_XCOM,
        ShieldMaterial::Hdpe => HDPE_XCOM,
        ShieldMaterial::Water => WATER_XCOM,
        ShieldMaterial::Concrete => CONCRETE_XCOM,
    }
}

/// Mass attenuation coefficient mu/rho(E) \[cm^2/g\], log-log interpolated, edge-aware.
/// Energies outside 10 keV .. 10 MeV are clamped to the table ends.
pub fn mass_attenuation_cm2_g(material: ShieldMaterial, energy_kev: f64) -> f64 {
    let tab = xcom_table(material);
    let e = energy_kev.clamp(tab[0].0, tab[tab.len() - 1].0);
    // Last segment [i, i+1] with E_i <= e <= E_{i+1} and E_i < E_{i+1}: at an edge energy
    // this picks the segment *above* the edge (value just above the edge).
    let mut seg = 0usize;
    for i in 0..tab.len() - 1 {
        let (e0, e1) = (tab[i].0, tab[i + 1].0);
        if e1 > e0 && e >= e0 && e <= e1 {
            seg = i;
        }
    }
    let (e0, _) = tab[seg];
    let (e1, m1) = tab[seg + 1];
    if (e1 - e0).abs() < 1e-12 {
        return m1;
    }
    // edge-free run of strictly increasing energies around the segment
    let (mut lo, mut hi) = (seg, seg + 1);
    while lo > 0 && tab[lo - 1].0 < tab[lo].0 {
        lo -= 1;
    }
    while hi + 1 < tab.len() && tab[hi + 1].0 > tab[hi].0 {
        hi += 1;
    }
    pchip_loglog(&tab[lo..=hi], e)
}

/// Monotone cubic (Fritsch-Carlson / PCHIP, scipy end-slope rule) interpolation of ln y against
/// ln x through `pts` (strictly increasing x, y > 0) at `x`. Passes through every node; used for
/// mu/rho between the NIST grid energies instead of straight log-log lines, which miss the
/// curvature of the photoelectric/Compton crossover (benchmark g, leave-one-out).
pub(crate) fn pchip_loglog(pts: &[(f64, f64)], x: f64) -> f64 {
    let n = pts.len();
    let xs: Vec<f64> = pts.iter().map(|p| p.0.ln()).collect();
    let ys: Vec<f64> = pts.iter().map(|p| p.1.ln()).collect();
    let lx = x.ln();
    let h: Vec<f64> = (0..n - 1).map(|i| xs[i + 1] - xs[i]).collect();
    let d: Vec<f64> = (0..n - 1).map(|i| (ys[i + 1] - ys[i]) / h[i]).collect();
    let mut m = vec![0.0; n];
    if n == 2 {
        m = vec![d[0]; 2];
    } else {
        for i in 1..n - 1 {
            if d[i - 1] * d[i] > 0.0 {
                let (w1, w2) = (2.0 * h[i] + h[i - 1], h[i] + 2.0 * h[i - 1]);
                m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
            }
        }
        let end = |h0: f64, h1: f64, d0: f64, d1: f64| {
            let s = ((2.0 * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
            if s * d0 <= 0.0 {
                0.0
            } else if d0 * d1 <= 0.0 && s.abs() > 3.0 * d0.abs() {
                3.0 * d0
            } else {
                s
            }
        };
        m[0] = end(h[0], h[1], d[0], d[1]);
        m[n - 1] = end(h[n - 2], h[n - 3], d[n - 2], d[n - 3]);
    }
    let i = (0..n - 1)
        .rev()
        .find(|&i| lx >= xs[i])
        .unwrap_or(0)
        .min(n - 2);
    let t = ((lx - xs[i]) / h[i]).clamp(0.0, 1.0);
    let (t2, t3) = (t * t, t * t * t);
    let v = (2.0 * t3 - 3.0 * t2 + 1.0) * ys[i]
        + (t3 - 2.0 * t2 + t) * h[i] * m[i]
        + (-2.0 * t3 + 3.0 * t2) * ys[i + 1]
        + (t3 - t2) * h[i] * m[i + 1];
    v.exp()
}

/// Linear attenuation coefficient mu(E) \[1/cm\].
pub fn linear_attenuation_per_cm(material: ShieldMaterial, energy_kev: f64) -> f64 {
    mass_attenuation_cm2_g(material, energy_kev) * material.density_g_cm3()
}

/// Half-value layer \[mm\]: thickness that transmits 50% of a narrow beam.
pub fn hvl_mm(material: ShieldMaterial, energy_kev: f64) -> f64 {
    10.0 * std::f64::consts::LN_2 / linear_attenuation_per_cm(material, energy_kev)
}

/// Tenth-value layer \[mm\]: thickness that transmits 10% of a narrow beam.
pub fn tvl_mm(material: ShieldMaterial, energy_kev: f64) -> f64 {
    10.0 * std::f64::consts::LN_10 / linear_attenuation_per_cm(material, energy_kev)
}

/// Beer-Lambert slab transmission I/I0 = exp(-mu x) for thickness `thickness_mm`.
pub fn slab_transmission(material: ShieldMaterial, energy_kev: f64, thickness_mm: f64) -> f64 {
    (-linear_attenuation_per_cm(material, energy_kev) * thickness_mm.max(0.0) / 10.0).exp()
}

/// Open (unshielded) fraction of a uniform flood beam over a detector face of
/// `face_area_mm2` that passes through a circular collimator hole of diameter `aperture_mm`.
pub fn collimator_open_fraction(aperture_mm: Option<f64>, face_area_mm2: f64) -> f64 {
    match aperture_mm {
        Some(d) if d > 0.0 => {
            if face_area_mm2 <= 0.0 {
                return 1.0;
            }
            let hole = std::f64::consts::PI * 0.25 * d * d;
            (hole / face_area_mm2).clamp(0.0, 1.0)
        }
        _ => 0.0,
    }
}

/// Transmission of one layer: open fraction f passes freely, the rest is Beer-Lambert attenuated.
pub fn layer_transmission(layer: &ShieldLayer, energy_kev: f64, face_area_mm2: f64) -> f64 {
    let f_open = collimator_open_fraction(layer.aperture_mm, face_area_mm2);
    let t_slab = slab_transmission(layer.material, energy_kev, layer.thickness_mm);
    (f_open + (1.0 - f_open) * t_slab).clamp(0.0, 1.0)
}

/// Narrow-beam transmission of a layer stack for a uniform parallel flood beam over the
/// detector face. Collimator holes are coaxial: a ray at area-radius `a` passes openly
/// through every layer whose hole area exceeds `a` and is attenuated by all others, so the
/// result is an area-weighted sum over annuli. Without holes this is the plain product of
/// slab transmissions. (Multiplying per-layer open fractions would treat aligned holes as
/// uncorrelated and undercount the open path.)
pub fn stack_transmission(layers: &[ShieldLayer], energy_kev: f64, face_area_mm2: f64) -> f64 {
    if face_area_mm2 <= 0.0 {
        return layers
            .iter()
            .map(|l| layer_transmission(l, energy_kev, face_area_mm2))
            .product();
    }
    let holes: Vec<(f64, f64)> = layers
        .iter()
        .map(|l| {
            let hole = collimator_open_fraction(l.aperture_mm, face_area_mm2) * face_area_mm2;
            (
                hole,
                slab_transmission(l.material, energy_kev, l.thickness_mm),
            )
        })
        .collect();
    let mut bounds: Vec<f64> = holes.iter().map(|h| h.0).filter(|&a| a > 0.0).collect();
    bounds.push(face_area_mm2);
    bounds.sort_by(f64::total_cmp);
    bounds.dedup();
    let mut prev = 0.0;
    let mut total = 0.0;
    for b in bounds {
        let t: f64 = holes.iter().filter(|h| h.0 < b).map(|h| h.1).product();
        total += (b - prev) / face_area_mm2 * t;
        prev = b;
    }
    total.clamp(0.0, 1.0)
}

/// Whether Beer-Lambert photon attenuation applies to the particle species.
pub fn is_photon(particle: &str) -> bool {
    matches!(
        particle.trim().to_ascii_lowercase().as_str(),
        "gamma" | "photon" | "x-ray" | "xray"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShieldLayerReport {
    pub material: String,
    pub thickness_mm: f64,
    #[serde(default)]
    pub aperture_mm: Option<f64>,
    pub density_g_cm3: f64,
    pub mu_rho_cm2_g: f64,
    pub mu_per_cm: f64,
    pub hvl_mm: f64,
    pub tvl_mm: f64,
    pub mean_free_paths: f64,
    pub open_fraction: f64,
    pub transmission: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShieldLineTransmission {
    pub energy_kev: f64,
    pub intensity: f64,
    pub transmission: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShieldingReport {
    /// Reference energy for the per-layer numbers (primary line).
    pub energy_kev: f64,
    pub particle: String,
    pub photon_attenuation_applied: bool,
    pub layers: Vec<ShieldLayerReport>,
    /// Stack transmission at the reference energy.
    pub total_transmission: f64,
    /// Intensity-weighted transmission over all emission lines.
    pub weighted_transmission: f64,
    pub lines: Vec<ShieldLineTransmission>,
    /// Total stack areal density \[g/cm^2\].
    pub areal_density_g_cm2: f64,
    pub total_thickness_mm: f64,
    pub model: String,
    /// Observed broad-beam transmission from physical 3D Geant4 transport (LOD-1/LOD-2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_g4_transmission: Option<f64>,
    /// Broad-beam build-up factor `observed_g4_transmission / narrow_beam_beer_lambert` (LOD-1/LOD-2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_up_factor: Option<f64>,
    /// Secondary X-ray fluorescence events from the shield entering the crystal (LOD-1/LOD-2 only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluorescence_events: Option<u64>,
}

/// Builds the per-layer Beer-Lambert / HVL / TVL report for the active source.
pub fn compute_shielding_report(
    layers: &[ShieldLayer],
    particle: &str,
    isotope: Option<&str>,
    energy_kev: f64,
    face_area_mm2: f64,
) -> ShieldingReport {
    let mix_specs: Vec<&df_schema::IsotopeSpec> = isotope
        .map(|raw| {
            raw.split('+')
                .filter_map(|tok| lookup_isotope(tok.trim()))
                .collect()
        })
        .unwrap_or_default();
    let iso = if mix_specs.len() == 1 {
        Some(mix_specs[0])
    } else {
        None
    };
    let is_muon = !mix_specs.is_empty()
        && mix_specs
            .iter()
            .all(|s| s.id.eq_ignore_ascii_case("Cosmic-Muon"));
    let photon = !is_muon
        && if !mix_specs.is_empty() {
            mix_specs.iter().any(|s| is_photon(s.particle))
        } else {
            is_photon(particle)
        };
    let e_ref = if !mix_specs.is_empty() {
        mix_specs
            .iter()
            .map(|s| s.primary_energy_kev)
            .fold(0.0_f64, f64::max)
    } else {
        energy_kev
    };

    let mut layer_reports = Vec::with_capacity(layers.len());
    for l in layers {
        let mu_rho = mass_attenuation_cm2_g(l.material, e_ref);
        let mu = mu_rho * l.material.density_g_cm3();
        let open = collimator_open_fraction(l.aperture_mm, face_area_mm2);
        let t = if photon {
            layer_transmission(l, e_ref, face_area_mm2)
        } else {
            1.0
        };
        layer_reports.push(ShieldLayerReport {
            material: l.material.label().to_string(),
            thickness_mm: l.thickness_mm,
            aperture_mm: l.aperture_mm,
            density_g_cm3: l.material.density_g_cm3(),
            mu_rho_cm2_g: mu_rho,
            mu_per_cm: mu,
            hvl_mm: hvl_mm(l.material, e_ref),
            tvl_mm: tvl_mm(l.material, e_ref),
            mean_free_paths: mu * l.thickness_mm / 10.0,
            open_fraction: open,
            transmission: t,
        });
    }
    let total_transmission: f64 = layer_reports.iter().map(|r| r.transmission).product();

    let line_list: Vec<(f64, f64)> = if mix_specs.len() > 1 && !is_muon {
        mix_specs
            .iter()
            .flat_map(|s| s.lines.iter().map(|l| (l.energy_kev, l.intensity)))
            .collect()
    } else {
        match iso {
            Some(s) if !s.lines.is_empty() && !is_muon => s
                .lines
                .iter()
                .map(|l| (l.energy_kev, l.intensity))
                .collect(),
            _ => vec![(e_ref, 1.0)],
        }
    };
    let lines: Vec<ShieldLineTransmission> = line_list
        .iter()
        .map(|&(e, w)| ShieldLineTransmission {
            energy_kev: e,
            intensity: w,
            transmission: if photon {
                stack_transmission(layers, e, face_area_mm2)
            } else {
                1.0
            },
        })
        .collect();
    let w_sum: f64 = lines.iter().map(|l| l.intensity).sum();
    let weighted_transmission = if w_sum > 0.0 {
        lines
            .iter()
            .map(|l| l.intensity * l.transmission)
            .sum::<f64>()
            / w_sum
    } else {
        total_transmission
    };

    ShieldingReport {
        energy_kev: e_ref,
        particle: iso.map(|s| s.particle).unwrap_or(particle).to_string(),
        photon_attenuation_applied: photon && !layers.is_empty(),
        areal_density_g_cm2: layers
            .iter()
            .map(|l| l.material.density_g_cm3() * l.thickness_mm / 10.0)
            .sum(),
        total_thickness_mm: layers.iter().map(|l| l.thickness_mm).sum(),
        layers: layer_reports,
        total_transmission,
        weighted_transmission,
        lines,
        model: if photon {
            "Beer-Lambert narrow-beam (NIST XCOM mu/rho, no build-up)".to_string()
        } else {
            "Non-photon source: photon attenuation not applied (charged-particle stopping not modeled)"
                .to_string()
        },
        observed_g4_transmission: None,
        build_up_factor: None,
        fluorescence_events: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slab(m: ShieldMaterial, t: f64) -> ShieldLayer {
        ShieldLayer {
            material: m,
            thickness_mm: t,
            aperture_mm: None,
        }
    }

    #[test]
    fn lead_hvl_at_662_kev_is_about_six_mm_and_beer_lambert_is_exact() {
        let hvl = hvl_mm(ShieldMaterial::Pb, 661.66);
        assert!((5.0..7.0).contains(&hvl), "Pb HVL(662 keV) = {hvl:.3} mm");
        // One HVL transmits exactly 50%, one TVL exactly 10%.
        let t_hvl = slab_transmission(ShieldMaterial::Pb, 661.66, hvl);
        assert!((t_hvl - 0.5).abs() < 1e-12);
        let tvl = tvl_mm(ShieldMaterial::Pb, 661.66);
        assert!((slab_transmission(ShieldMaterial::Pb, 661.66, tvl) - 0.1).abs() < 1e-12);
        assert!((tvl / hvl - std::f64::consts::LN_10 / std::f64::consts::LN_2).abs() < 1e-9);
        // Two HVLs -> 25% (multiplicative layers)
        let two = stack_transmission(
            &[slab(ShieldMaterial::Pb, hvl), slab(ShieldMaterial::Pb, hvl)],
            661.66,
            9.0,
        );
        assert!((two - 0.25).abs() < 1e-12);
        // Tabulated XCOM node reproduced exactly
        assert!((mass_attenuation_cm2_g(ShieldMaterial::Pb, 1000.0) - 0.07102).abs() < 1e-12);
    }

    #[test]
    fn aluminium_hvl_and_lead_k_edge_follow_xcom() {
        let hvl_al = hvl_mm(ShieldMaterial::Al, 661.66);
        assert!((30.0..38.0).contains(&hvl_al), "Al HVL = {hvl_al:.2} mm");
        let t = slab_transmission(ShieldMaterial::Al, 661.66, 10.0);
        let mu = linear_attenuation_per_cm(ShieldMaterial::Al, 661.66);
        assert!((t - (-mu).exp()).abs() < 1e-12);
        // K-edge jump in lead at 88.0 keV
        let below = mass_attenuation_cm2_g(ShieldMaterial::Pb, 87.9);
        let above = mass_attenuation_cm2_g(ShieldMaterial::Pb, 88.1);
        assert!(above / below > 3.5, "Pb K-edge ratio {:.2}", above / below);
        // Monotonic decrease in the Compton region for every material
        for m in ShieldMaterial::ALL {
            assert!(
                mass_attenuation_cm2_g(m, 500.0) > mass_attenuation_cm2_g(m, 1500.0),
                "{m:?}"
            );
        }
    }

    fn material_by_name(name: &str) -> ShieldMaterial {
        match name {
            "Pb" => ShieldMaterial::Pb,
            "W" => ShieldMaterial::W,
            "Cu" => ShieldMaterial::Cu,
            "Fe" => ShieldMaterial::Fe,
            "Al" => ShieldMaterial::Al,
            "Water" => ShieldMaterial::Water,
            "Concrete" => ShieldMaterial::Concrete,
            other => panic!("unknown material {other}"),
        }
    }

    /// Benchmark g (validation/benchmarks/g_shielding_narrow_beam): tables vs NIST SRD 126.
    #[test]
    #[ignore = "requires local validation/calibration datasets excluded from public release"]
    fn shielding_matches_nist_mu_rho() {
        let csv = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../validation/benchmarks/g_shielding_narrow_beam/nist_mu_rho.csv");
        let text = std::fs::read_to_string(&csv).expect("nist_mu_rho.csv");
        // (material, edge label, keV, mu/rho)
        let rows: Vec<(String, String, f64, f64)> = text
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("material,"))
            .map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                (
                    f[0].to_string(),
                    f[1].to_string(),
                    f[2].parse().unwrap(),
                    f[3].parse().unwrap(),
                )
            })
            .collect();
        assert!(rows.len() > 80);

        let (mut grid_max, mut loo_max, mut tr_max) = (0.0f64, 0.0f64, 0.0f64);
        let mut loo_lin_max = 0.0f64;
        let mut failures: Vec<String> = Vec::new();
        for (i, (mat, edge, e, mu_ref)) in rows.iter().enumerate() {
            let m = material_by_name(mat);
            let below_edge = rows
                .get(i + 1)
                .is_some_and(|n| &n.0 == mat && !n.1.is_empty() && (n.2 - e).abs() < 1e-9);
            let e_eval = if below_edge {
                e * (1.0 - 1e-4)
            } else if !edge.is_empty() {
                e * (1.0 + 1e-4)
            } else {
                *e
            };
            let ours = mass_attenuation_cm2_g(m, e_eval);
            let rel = (ours / mu_ref - 1.0).abs();
            if rel > 0.005 {
                failures.push(format!(
                    "{mat} {e} keV: {ours:.5} vs NIST {mu_ref} ({rel:.4})"
                ));
            }
            grid_max = grid_max.max(rel);

            let mu_lin_ref = mu_ref * m.density_g_cm3();
            for t_ref in [0.9f64, 0.1, 1e-2, 1e-4] {
                let x_mm = -t_ref.ln() / mu_lin_ref * 10.0;
                let t = slab_transmission(m, e_eval, x_mm);
                tr_max = tr_max.max((t.ln() / t_ref.ln() - 1.0).abs());
            }

            // Leave-one-out: interpolate log-log from the neighbours on the NIST grid.
            if i == 0 || i + 1 >= rows.len() {
                continue;
            }
            let (p, n) = (&rows[i - 1], &rows[i + 1]);
            if &p.0 != mat || &n.0 != mat || !(p.2 < *e && *e < n.2) {
                continue;
            }
            let t = (e.ln() - p.2.ln()) / (n.2.ln() - p.2.ln());
            let interp = (p.3.ln() + t * (n.3.ln() - p.3.ln())).exp();
            let loo_linear = (interp / mu_ref - 1.0).abs();
            loo_lin_max = loo_lin_max.max(loo_linear);
            // r3: PCHIP through the remaining nodes of the edge-free run around the gap
            let mut lo = i - 1;
            while lo > 0 && rows[lo - 1].0 == *mat && rows[lo - 1].2 < rows[lo].2 {
                lo -= 1;
            }
            let mut hi = i + 1;
            while hi + 1 < rows.len() && rows[hi + 1].0 == *mat && rows[hi + 1].2 > rows[hi].2 {
                hi += 1;
            }
            let run: Vec<(f64, f64)> = (lo..=hi)
                .filter(|&j| j != i)
                .map(|j| (rows[j].2, rows[j].3))
                .collect();
            let loo = (pchip_loglog(&run, *e) / mu_ref - 1.0).abs();
            if loo > 0.05 {
                eprintln!("loo {mat} {e} keV: {loo:.4} (linear {loo_linear:.4})");
            }
            loo_max = loo_max.max(loo);
        }
        eprintln!(
            "benchmark g: grid_mu_rho_rel_max={grid_max:.5} loo_interpolation_rel_max={loo_max:.5} \
             (log-log linear, first run: {loo_lin_max:.5}) transmission_log_rel_max={tr_max:.5} rows={}",
            rows.len()
        );
        assert!(
            failures.is_empty(),
            "grid deviations > 0.5%:\n{}",
            failures.join("\n")
        );
        assert!(tr_max <= 0.005);
        // Acceptance 0.05. The first run (log-log linear, results.json) FAILED with 0.100 at
        // Cu 150 keV (photoelectric/Compton crossover on a grid twice as coarse as the shipped
        // one); r3 (PCHIP, results_r3.json) passes. The first-run number is kept in the files.
        assert!(
            loo_lin_max > 0.05,
            "the first-run linear scheme must still reproduce its recorded FAIL"
        );
        assert!(loo_max <= 0.05, "leave-one-out interpolation {loo_max:.4}");
    }

    /// Benchmark g, run r2: per-process leave-one-out on the NIST XCOM process columns.
    /// Criterion fixed in benchmark.json -> rerun_r2 before the run: loo <= 0.05.
    #[test]
    fn xcom_process_wise_leave_one_out() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../calibration/cache/nist_xcom");
        let (mut worst, mut worst_at) = (0.0f64, String::new());
        let mut per_proc = [0.0f64; 3]; // coherent, incoherent, photoelectric (own columns)
        let (mut n_nodes, mut n_files) = (0usize, 0usize);
        for mat in ["Pb", "W", "Cu", "Fe", "Al", "Water", "Concrete"] {
            let Ok(text) = std::fs::read_to_string(dir.join(format!("{mat}_xcom.txt"))) else {
                eprintln!("xcom r2: {mat}_xcom.txt missing, skipped");
                continue;
            };
            n_files += 1;
            // E, coh, inc, pe, pair_n, pair_e, total_with_coh
            let r: Vec<[f64; 7]> = text
                .lines()
                .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
                .map(|l| {
                    let f: Vec<f64> = l
                        .split_whitespace()
                        .take(7)
                        .map(|x| x.parse().unwrap())
                        .collect();
                    [f[0], f[1], f[2], f[3], f[4], f[5], f[6]]
                })
                .collect();
            // edge-free runs: split where photoelectric rises with energy
            let mut start = 0;
            for end in 1..=r.len() {
                if end < r.len() && r[end][3] <= r[end - 1][3] {
                    continue;
                }
                for i in start + 1..end.saturating_sub(1) {
                    let col = |c: usize| -> Vec<(f64, f64)> {
                        (start..end)
                            .filter(|&j| j != i)
                            .map(|j| (r[j][0], r[j][c]))
                            .collect()
                    };
                    let pair: Vec<(f64, f64)> = (start..end)
                        .filter(|&j| j != i)
                        .map(|j| (r[j][0], r[j][4] + r[j][5]))
                        .collect();
                    let k = pair.iter().position(|p| p.0 > r[i][0]).unwrap();
                    let (a, b) = (pair[k - 1], pair[k]);
                    let pair_i = a.1 + (b.1 - a.1) * (r[i][0] - a.0) / (b.0 - a.0);
                    let p: Vec<f64> = (1..=3).map(|c| pchip_loglog(&col(c), r[i][0])).collect();
                    for (c, pv) in p.iter().enumerate() {
                        per_proc[c] = per_proc[c].max((pv / r[i][c + 1] - 1.0).abs());
                    }
                    let sum = p.iter().sum::<f64>() + pair_i;
                    let rel = (sum / r[i][6] - 1.0).abs();
                    n_nodes += 1;
                    if rel > worst {
                        worst = rel;
                        worst_at = format!("{mat} {} MeV", r[i][0]);
                    }
                }
                start = end;
            }
        }
        eprintln!(
            "benchmark g r2: files={n_files} nodes={n_nodes} loo_interpolation_rel_max={worst:.5} \
             at {worst_at}; per-process max rel coh={:.5} inc={:.5} pe={:.5}",
            per_proc[0], per_proc[1], per_proc[2]
        );
        if n_files == 7 {
            assert!(worst <= 0.05, "process-wise loo {worst:.4} at {worst_at}");
        }
    }

    #[test]
    fn aligned_collimator_holes_are_not_multiplied() {
        let face = 9.0;
        let w = |d: f64| ShieldLayer {
            material: ShieldMaterial::W,
            thickness_mm: 20.0,
            aperture_mm: Some(d),
        };
        let f = collimator_open_fraction(Some(2.0), face);
        let t = slab_transmission(ShieldMaterial::W, 661.66, 20.0);
        // Two aligned 2 mm holes: the open path is still f, not f^2.
        let two = stack_transmission(&[w(2.0), w(2.0)], 661.66, face);
        assert!((two - (f + (1.0 - f) * t * t)).abs() < 1e-12, "{two}");
        // Nested holes 1 mm and 2 mm: inner disc open, annulus through one wall, rest both.
        let f1 = collimator_open_fraction(Some(1.0), face);
        let nested = stack_transmission(&[w(2.0), w(1.0)], 661.66, face);
        let expect = f1 + (f - f1) * t + (1.0 - f) * t * t;
        assert!((nested - expect).abs() < 1e-12, "{nested} vs {expect}");
        // Order of layers does not matter for a parallel beam.
        let swapped = stack_transmission(&[w(1.0), w(2.0)], 661.66, face);
        assert!((nested - swapped).abs() < 1e-15);
        // Plain slab under a collimator: everything passes the slab.
        let pb = slab(ShieldMaterial::Pb, 5.0);
        let tp = slab_transmission(ShieldMaterial::Pb, 661.66, 5.0);
        let mixed = stack_transmission(&[w(2.0), pb], 661.66, face);
        assert!((mixed - tp * (f + (1.0 - f) * t)).abs() < 1e-12);
    }

    #[test]
    fn collimator_hole_and_multiline_report() {
        // 2 mm hole on a 3x3 mm face: open fraction = pi/9
        let f = collimator_open_fraction(Some(2.0), 9.0);
        assert!((f - std::f64::consts::PI / 9.0).abs() < 1e-12);
        let col = ShieldLayer {
            material: ShieldMaterial::W,
            thickness_mm: 50.0,
            aperture_mm: Some(2.0),
        };
        let t = layer_transmission(&col, 661.66, 9.0);
        assert!(t > f && t < f + 1e-3);

        let rep = compute_shielding_report(
            &[slab(ShieldMaterial::Pb, 5.0)],
            "gamma",
            Some("Cs-137"),
            661.66,
            9.0,
        );
        assert!(rep.photon_attenuation_applied);
        // 32 keV Ba X-ray is essentially fully absorbed by 5 mm Pb, the 662 keV line is not.
        let xr = rep.lines.iter().find(|l| l.energy_kev < 40.0).unwrap();
        assert!(xr.transmission < 1e-10);
        assert!(rep.total_transmission > 0.5 && rep.total_transmission < 0.6);

        let mu_rep = compute_shielding_report(
            &[slab(ShieldMaterial::Pb, 50.0)],
            "mu-",
            Some("Cosmic-Muon"),
            4.0e6,
            100.0,
        );
        assert!(!mu_rep.photon_attenuation_applied);
        assert_eq!(mu_rep.total_transmission, 1.0);
    }
}
