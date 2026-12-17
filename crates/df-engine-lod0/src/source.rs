//! Primary photon sources for the LOD-0 walk (and the matching Geant4 runner configuration):
//! pencil beam, isotropic point and disk sources, collimated beam; one energy or the gamma lines
//! of a nuclide. Isotropic sources emit only into the cone that can reach the crystal; the
//! fraction of 4π that cone covers is reported as the geometric efficiency.

use df_core::Rng;

/// Gamma lines (energy keV, photons per decay) of a `source.nuclide` key. They come from the
/// shared library table (`df_schema::builtin_isotopes`, ENSDF via LiveChart, benchmark j) without
/// the X-ray groups; Na-22 includes the two annihilation photons per β⁺.
pub fn nuclide_lines(name: &str) -> Option<Vec<(f64, f64)>> {
    if !df_schema::NUCLIDES.contains(&name) {
        return None;
    }
    let spec = df_schema::nuclide_isotope_id(name).and_then(df_schema::lookup_isotope)?;
    Some(
        spec.lines
            .iter()
            .filter(|l| !l.label.contains("X-ray"))
            .map(|l| (l.energy_kev, l.intensity))
            .collect(),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub enum SourceKind {
    /// Along +z on the axis x = y = 0.
    Pencil,
    /// Isotropic point on the axis, `distance_mm` before the entrance face, cone cos θ ≥ `cos_max`.
    Point { distance_mm: f64, cos_max: f64 },
    /// Isotropic, uniform over a disk of `radius_mm`, `distance_mm` before the face; cone `cos_max`.
    Disk {
        radius_mm: f64,
        distance_mm: f64,
        cos_max: f64,
    },
    /// Parallel to +z, uniform over a disk of `radius_mm` around the axis.
    Beam { radius_mm: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceModel {
    pub kind: SourceKind,
    /// (energy keV, emission probability), at least one line.
    pub lines: Vec<(f64, f64)>,
}

impl SourceModel {
    pub fn mono_pencil(energy_kev: f64) -> Self {
        SourceModel {
            kind: SourceKind::Pencil,
            lines: vec![(energy_kev, 1.0)],
        }
    }

    /// `acceptance_radius_mm`: radius of a disk on the entrance face that covers the crystal
    /// cross-section; isotropic sources emit into the cone towards that disk.
    pub fn new(
        kind: &df_schema::SourceGeometry,
        acceptance_radius_mm: f64,
        lines: Vec<(f64, f64)>,
    ) -> Self {
        use df_schema::SourceGeometry as G;
        let cone = |reach: f64, d: f64| d / (reach * reach + d * d).sqrt();
        let kind = match *kind {
            G::Pencil => SourceKind::Pencil,
            G::Point { distance_mm } => SourceKind::Point {
                distance_mm,
                cos_max: cone(acceptance_radius_mm, distance_mm),
            },
            G::Disk {
                radius_mm,
                distance_mm,
            } => SourceKind::Disk {
                radius_mm,
                distance_mm,
                cos_max: cone(acceptance_radius_mm + radius_mm, distance_mm),
            },
            G::Beam { radius_mm } => SourceKind::Beam { radius_mm },
        };
        SourceModel { kind, lines }
    }

    pub fn is_mono_pencil(&self) -> bool {
        self.kind == SourceKind::Pencil && self.lines.len() == 1
    }

    pub fn max_energy_kev(&self) -> f64 {
        self.lines.iter().map(|l| l.0).fold(0.0, f64::max)
    }

    /// Fraction of 4π emitted into the simulated cone (1 for beams).
    pub fn geometric_efficiency(&self) -> f64 {
        match self.kind {
            SourceKind::Point { cos_max, .. } | SourceKind::Disk { cos_max, .. } => {
                0.5 * (1.0 - cos_max)
            }
            _ => 1.0,
        }
    }

    fn sample_energy(&self, rng: &mut Rng) -> f64 {
        if self.lines.len() == 1 {
            return self.lines[0].0;
        }
        let total: f64 = self.lines.iter().map(|l| l.1).sum();
        let mut u = rng.next_f64() * total;
        for &(e, w) in &self.lines {
            if u < w {
                return e;
            }
            u -= w;
        }
        self.lines[self.lines.len() - 1].0
    }

    /// Start point, unit direction and energy of one primary; `z_face` is the entrance-face z.
    /// A mono-energetic pencil beam draws no random numbers.
    pub fn sample(&self, rng: &mut Rng, z_face: f64) -> ([f64; 3], [f64; 3], f64) {
        let e = self.sample_energy(rng);
        let disk = |rng: &mut Rng, r: f64| {
            let rho = r * rng.next_f64().sqrt();
            let phi = std::f64::consts::TAU * rng.next_f64();
            (rho * phi.cos(), rho * phi.sin())
        };
        let cone = |rng: &mut Rng, cos_max: f64| {
            let c = 1.0 - rng.next_f64() * (1.0 - cos_max);
            let s = (1.0 - c * c).max(0.0).sqrt();
            let phi = std::f64::consts::TAU * rng.next_f64();
            [s * phi.cos(), s * phi.sin(), c]
        };
        match self.kind {
            SourceKind::Pencil => ([0.0, 0.0, z_face], [0.0, 0.0, 1.0], e),
            SourceKind::Point {
                distance_mm,
                cos_max,
            } => ([0.0, 0.0, z_face - distance_mm], cone(rng, cos_max), e),
            SourceKind::Disk {
                radius_mm,
                distance_mm,
                cos_max,
            } => {
                let (x, y) = disk(rng, radius_mm);
                ([x, y, z_face - distance_mm], cone(rng, cos_max), e)
            }
            SourceKind::Beam { radius_mm } => {
                let (x, y) = disk(rng, radius_mm);
                ([x, y, z_face], [0.0, 0.0, 1.0], e)
            }
        }
    }

    /// Extra `run_config.txt` lines for the Geant4 runner (same geometry, cone and lines).
    pub fn g4_config(&self) -> String {
        let (kind, r, d, c) = match self.kind {
            SourceKind::Pencil => ("pencil", 0.0, 0.0, 1.0),
            SourceKind::Point {
                distance_mm,
                cos_max,
            } => ("point", 0.0, distance_mm, cos_max),
            SourceKind::Disk {
                radius_mm,
                distance_mm,
                cos_max,
            } => ("disk", radius_mm, distance_mm, cos_max),
            SourceKind::Beam { radius_mm } => ("beam", radius_mm, 0.0, 1.0),
        };
        let lines: Vec<String> = self
            .lines
            .iter()
            .map(|(e, w)| format!("{e:.6}:{w:.6}"))
            .collect();
        format!(
            "source_kind={kind}\nsource_radius_mm={r:.6}\nsource_distance_mm={d:.6}\nsource_cos_max={c:.12}\nsource_lines={}\n",
            lines.join(";")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nuclide_lines_and_source_sampling() {
        assert_eq!(nuclide_lines("cs137").unwrap(), vec![(661.657, 0.851)]);
        assert!(nuclide_lines("am241").is_none());
        let co = SourceModel::new(
            &df_schema::SourceGeometry::Point { distance_mm: 10.0 },
            10.0,
            nuclide_lines("co60").unwrap(),
        );
        // cone half-angle 45°: geometric efficiency (1 − cos 45°)/2
        assert!((co.geometric_efficiency() - 0.5 * (1.0 - 0.5f64.sqrt())).abs() < 1e-12);
        let mut rng = Rng::new(1);
        let (mut hi, n) = (0, 100_000);
        for _ in 0..n {
            let (p, d, e) = co.sample(&mut rng, 0.0);
            assert_eq!(p, [0.0, 0.0, -10.0]);
            assert!(d[2] >= 0.5f64.sqrt() - 1e-12);
            if e > 1300.0 {
                hi += 1;
            }
        }
        let want = 0.999_826 / (0.9985 + 0.999_826);
        assert!((hi as f64 / n as f64 - want).abs() < 0.005);
        // pencil + one line draws no random numbers
        let pen = SourceModel::mono_pencil(511.0);
        let mut a = Rng::new(9);
        let b0 = Rng::new(9).next_f64();
        assert_eq!(
            pen.sample(&mut a, 2.0),
            ([0.0, 0.0, 2.0], [0.0, 0.0, 1.0], 511.0)
        );
        assert_eq!(a.next_f64(), b0);
        let beam = SourceModel::new(
            &df_schema::SourceGeometry::Beam { radius_mm: 1.0 },
            3.0,
            vec![(662.0, 1.0)],
        );
        assert_eq!(beam.geometric_efficiency(), 1.0);
        let (p, d, _) = beam.sample(&mut rng, 0.0);
        assert!(p[0].hypot(p[1]) <= 1.0 && d == [0.0, 0.0, 1.0]);
        assert!(co.g4_config().contains("source_kind=point\n"));
        assert!(co
            .g4_config()
            .contains("source_lines=1173.228000:0.998500;1332.492000:0.999830"));
    }
}
