use df_core::{sha256_bytes, E_CHARGE};
use df_spice_bridge::PwlPulse;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

pub mod fem_field;

#[cfg(test)]
#[path = "hecht_fem_tests.rs"]
mod hecht_fem_tests;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SemiconductorMaterial {
    pub name: &'static str,
    /// Low-field electron mobility [m^2/(V*s)].
    pub mu0_e: f64,
    /// Electron saturation velocity [m/s].
    pub vsat_e: f64,
    /// Electron Canali beta exponent.
    pub beta_e: f64,
    /// Low-field hole mobility [m^2/(V*s)].
    pub mu0_h: f64,
    /// Hole saturation velocity [m/s].
    pub vsat_h: f64,
    /// Hole Canali beta exponent.
    pub beta_h: f64,
    /// Mean e-h pair creation energy \[eV\].
    pub pair_energy_ev: f64,
}

impl SemiconductorMaterial {
    pub fn silicon_300k() -> Self {
        Self {
            name: "Silicon (300 K, Canali)",
            mu0_e: 0.1417,
            vsat_e: 1.07e5,
            beta_e: 1.109,
            mu0_h: 0.0470,
            vsat_h: 8.37e4,
            beta_h: 1.213,
            pair_energy_ev: 3.62,
        }
    }

    pub fn cdte_300k() -> Self {
        Self {
            name: "CdTe (300 K)",
            mu0_e: 0.1100,
            vsat_e: 1.0e5,
            beta_e: 1.2,
            mu0_h: 0.0100,
            vsat_h: 6.0e4,
            beta_h: 1.2,
            pair_energy_ev: 4.43,
        }
    }

    pub fn czt_300k() -> Self {
        Self {
            name: "CZT (300 K)",
            mu0_e: 0.1000,
            vsat_e: 1.0e5,
            beta_e: 1.2,
            mu0_h: 0.0050,
            vsat_h: 4.0e4,
            beta_h: 1.2,
            pair_energy_ev: 4.64,
        }
    }

    pub fn hpge_77k() -> Self {
        Self {
            name: "HPGe (77 K)",
            mu0_e: 3.6,
            vsat_e: 9.5e4,
            beta_e: 1.32,
            mu0_h: 4.2,
            vsat_h: 9.0e4,
            beta_h: 1.35,
            pair_energy_ev: 2.96,
        }
    }

    pub fn gaas_300k() -> Self {
        Self {
            name: "GaAs (300 K)",
            mu0_e: 0.8500,
            vsat_e: 1.0e5,
            beta_e: 1.2,
            mu0_h: 0.0400,
            vsat_h: 8.0e4,
            beta_h: 1.2,
            pair_energy_ev: 4.20,
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "si" | "silicon" => Ok(Self::silicon_300k()),
            "cdte" => Ok(Self::cdte_300k()),
            "czt" | "cdznte" => Ok(Self::czt_300k()),
            "hpge" | "ge" => Ok(Self::hpge_77k()),
            "gaas" => Ok(Self::gaas_300k()),
            other => Err(format!(
                "Unknown semiconductor '{other}' (supported: si|cdte|czt|hpge|gaas)"
            )),
        }
    }

    /// Velocity vector [m/s] under electric field `e_vm` [V/m] via Canali saturation law.
    pub fn drift_velocity(&self, e_vm: [f64; 3], is_electron: bool) -> [f64; 3] {
        let emag = (e_vm[0] * e_vm[0] + e_vm[1] * e_vm[1] + e_vm[2] * e_vm[2]).sqrt();
        if emag < 1e-12 {
            return [0.0, 0.0, 0.0];
        }
        let (mu0, vsat, beta, sign) = if is_electron {
            (self.mu0_e, self.vsat_e, self.beta_e, -1.0)
        } else {
            (self.mu0_h, self.vsat_h, self.beta_h, 1.0)
        };
        let ratio = (mu0 * emag / vsat).powf(beta);
        let mu = mu0 / (1.0 + ratio).powf(1.0 / beta);
        [
            sign * mu * e_vm[0],
            sign * mu * e_vm[1],
            sign * mu * e_vm[2],
        ]
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FieldSample {
    pub e_vm: [f64; 3],
    pub ew_per_m: [f64; 3],
    pub phi_w: f64,
}

/// Structured 1D/2D/3D electrostatic & weighting-potential grid imported from COMSOL 6.x `.txt`.
#[derive(Debug, Clone)]
pub struct ComsolFieldGrid {
    pub sha256: String,
    pub xs_m: Vec<f64>,
    pub ys_m: Vec<f64>,
    pub zs_m: Vec<f64>,
    pub samples: Vec<FieldSample>,
}

fn coord_unit_scale(token: &str) -> f64 {
    let low = token.to_ascii_lowercase();
    if low.contains("(um)") || low.contains("[um]") || low.contains("(µm)") {
        1e-6
    } else if low.contains("(mm)") || low.contains("[mm]") {
        1e-3
    } else if low.contains("(cm)") || low.contains("[cm]") {
        1e-2
    } else {
        1.0
    }
}

#[derive(Debug, Default)]
struct ColumnMap {
    x: Option<(usize, f64)>,
    y: Option<(usize, f64)>,
    z: Option<(usize, f64)>,
    v: Option<usize>,
    ex: Option<usize>,
    ey: Option<usize>,
    ez: Option<usize>,
    vw: Option<usize>,
    ewx: Option<usize>,
    ewy: Option<usize>,
    ewz: Option<usize>,
}

fn parse_comsol_header(header_line: &str) -> ColumnMap {
    // COMSOL spreadsheet headers look like:
    // % X (mm)   Z (mm)   V (V)   es.Ex (V/m)   es.Ez (V/m)   Vw (1)   Ewx (1/m)   Ewz (1/m)
    let clean = header_line.trim_start_matches('%').trim();
    let raw_cols: Vec<String> = if clean.contains(',') {
        clean.split(',').map(|s| s.trim().to_string()).collect()
    } else {
        // Group "name (unit)" pairs together when whitespace-separated
        let toks: Vec<&str> = clean.split_whitespace().collect();
        let mut merged: Vec<String> = Vec::new();
        for tok in toks {
            if (tok.starts_with('(') || tok.starts_with('[')) && !merged.is_empty() {
                if let Some(last) = merged.last_mut() {
                    last.push(' ');
                    last.push_str(tok);
                }
            } else {
                merged.push(tok.to_string());
            }
        }
        merged
    };

    let mut map = ColumnMap::default();
    for (idx, col) in raw_cols.iter().enumerate() {
        let name = col
            .split(|c: char| c.is_whitespace() || c == '(' || c == '[')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let base = name.rsplit('.').next().unwrap_or(&name);
        let scale = coord_unit_scale(col);
        match base {
            "x" => map.x = Some((idx, scale)),
            "y" => map.y = Some((idx, scale)),
            "z" => map.z = Some((idx, scale)),
            "v" | "phi" | "potential" => map.v = Some(idx),
            "ex" => map.ex = Some(idx),
            "ey" => map.ey = Some(idx),
            "ez" => map.ez = Some(idx),
            "vw" | "phiw" | "phi_w" | "w_pot" => map.vw = Some(idx),
            "ewx" | "ew_x" => map.ewx = Some(idx),
            "ewy" | "ew_y" => map.ewy = Some(idx),
            "ewz" | "ew_z" => map.ewz = Some(idx),
            _ => {}
        }
    }
    map
}

fn quantize_coord(v: f64) -> i64 {
    // 1 nm quantization for grouping regular COMSOL grid nodes
    (v * 1e9).round() as i64
}

impl ComsolFieldGrid {
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path)
            .map_err(|e| format!("Cannot read COMSOL field file '{}': {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        Self::from_text(&text)
    }

    pub fn from_text(text: &str) -> Result<Self, String> {
        let hash = sha256_bytes(text.as_bytes());
        let mut last_header = String::new();
        let mut rows: Vec<Vec<f64>> = Vec::new();

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with('%') || trimmed.starts_with('#') {
                last_header = trimmed.to_string();
                continue;
            }
            let nums: Vec<f64> = trimmed
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .filter_map(|t| t.parse::<f64>().ok())
                .collect();
            if nums.len() >= 2 {
                rows.push(nums);
            }
        }

        if rows.len() < 2 {
            return Err("COMSOL field file contains fewer than 2 numeric rows".to_string());
        }

        let cmap = parse_comsol_header(&last_header);
        if cmap.x.is_none() && cmap.y.is_none() && cmap.z.is_none() {
            return Err(format!(
                "Could not identify coordinate columns in COMSOL header '{last_header}'"
            ));
        }

        let mut x_map: BTreeMap<i64, f64> = BTreeMap::new();
        let mut y_map: BTreeMap<i64, f64> = BTreeMap::new();
        let mut z_map: BTreeMap<i64, f64> = BTreeMap::new();

        let extract = |row: &[f64], col: Option<usize>| -> f64 {
            col.and_then(|i| row.get(i).copied()).unwrap_or(0.0)
        };

        for row in &rows {
            let x = cmap
                .x
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            let y = cmap
                .y
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            let z = cmap
                .z
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            x_map.entry(quantize_coord(x)).or_insert(x);
            y_map.entry(quantize_coord(y)).or_insert(y);
            z_map.entry(quantize_coord(z)).or_insert(z);
        }

        let xs_m: Vec<f64> = x_map.values().copied().collect();
        let ys_m: Vec<f64> = y_map.values().copied().collect();
        let zs_m: Vec<f64> = z_map.values().copied().collect();

        let x_idx_map: BTreeMap<i64, usize> =
            x_map.keys().enumerate().map(|(i, &k)| (k, i)).collect();
        let y_idx_map: BTreeMap<i64, usize> =
            y_map.keys().enumerate().map(|(i, &k)| (k, i)).collect();
        let z_idx_map: BTreeMap<i64, usize> =
            z_map.keys().enumerate().map(|(i, &k)| (k, i)).collect();

        let nx = xs_m.len();
        let ny = ys_m.len();
        let nz = zs_m.len();
        let total = nx * ny * nz;
        let mut samples = vec![FieldSample::default(); total];
        let mut potentials = vec![0.0_f64; total];
        let mut filled = vec![false; total];

        for row in &rows {
            let x = cmap
                .x
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            let y = cmap
                .y
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            let z = cmap
                .z
                .and_then(|(i, s)| row.get(i).map(|&v| v * s))
                .unwrap_or(0.0);
            let ix = x_idx_map[&quantize_coord(x)];
            let iy = y_idx_map[&quantize_coord(y)];
            let iz = z_idx_map[&quantize_coord(z)];
            let flat = (ix * ny + iy) * nz + iz;

            potentials[flat] = extract(row, cmap.v);
            samples[flat] = FieldSample {
                e_vm: [
                    extract(row, cmap.ex),
                    extract(row, cmap.ey),
                    extract(row, cmap.ez),
                ],
                ew_per_m: [
                    extract(row, cmap.ewx),
                    extract(row, cmap.ewy),
                    extract(row, cmap.ewz),
                ],
                phi_w: extract(row, cmap.vw),
            };
            filled[flat] = true;
        }

        if !filled.iter().all(|&ok| ok) {
            return Err(format!(
                "COMSOL grid is incomplete ({} populated out of {}x{}x{} regular nodes); export on a Regular Grid in COMSOL.",
                filled.iter().filter(|&&ok| ok).count(),
                nx,
                ny,
                nz
            ));
        }

        // Compute E = -grad(V) automatically if explicit Ex/Ey/Ez columns were absent
        let has_explicit_e = cmap.ex.is_some() || cmap.ey.is_some() || cmap.ez.is_some();
        if !has_explicit_e && cmap.v.is_some() {
            let grad = compute_neg_gradient(&xs_m, &ys_m, &zs_m, &potentials);
            for (s, g) in samples.iter_mut().zip(grad.iter()) {
                s.e_vm = *g;
            }
        }

        // Compute Ew = -grad(Vw) automatically if explicit Ewx/Ewy/Ewz columns were absent
        let has_explicit_ew = cmap.ewx.is_some() || cmap.ewy.is_some() || cmap.ewz.is_some();
        if !has_explicit_ew && cmap.vw.is_some() {
            let phi_w_vec: Vec<f64> = samples.iter().map(|s| s.phi_w).collect();
            let grad_w = compute_neg_gradient(&xs_m, &ys_m, &zs_m, &phi_w_vec);
            for (s, gw) in samples.iter_mut().zip(grad_w.iter()) {
                s.ew_per_m = *gw;
            }
        }

        Ok(Self {
            sha256: hash,
            xs_m,
            ys_m,
            zs_m,
            samples,
        })
    }

    pub fn dims(&self) -> (usize, usize, usize) {
        (self.xs_m.len(), self.ys_m.len(), self.zs_m.len())
    }

    pub fn bounds_m(&self) -> ([f64; 3], [f64; 3]) {
        (
            [self.xs_m[0], self.ys_m[0], self.zs_m[0]],
            [
                *self.xs_m.last().unwrap(),
                *self.ys_m.last().unwrap(),
                *self.zs_m.last().unwrap(),
            ],
        )
    }

    pub fn is_inside(&self, r_m: [f64; 3]) -> bool {
        let (lo, hi) = self.bounds_m();
        let check = |val: f64, a: f64, b: f64, n: usize| n <= 1 || (val > a && val < b);
        check(r_m[0], lo[0], hi[0], self.xs_m.len())
            && check(r_m[1], lo[1], hi[1], self.ys_m.len())
            && check(r_m[2], lo[2], hi[2], self.zs_m.len())
    }

    pub fn clamp_to_bounds(&self, r_m: [f64; 3]) -> [f64; 3] {
        let (lo, hi) = self.bounds_m();
        [
            r_m[0].clamp(lo[0], hi[0]),
            r_m[1].clamp(lo[1], hi[1]),
            r_m[2].clamp(lo[2], hi[2]),
        ]
    }

    fn idx(&self, ix: usize, iy: usize, iz: usize) -> usize {
        (ix * self.ys_m.len() + iy) * self.zs_m.len() + iz
    }

    /// Trilinear interpolation of `(E, Ew, Phi_w)` at position `r_m` \[m\].
    pub fn sample(&self, r_m: [f64; 3]) -> FieldSample {
        let (i0, i1, tx) = bracket(&self.xs_m, r_m[0]);
        let (j0, j1, ty) = bracket(&self.ys_m, r_m[1]);
        let (k0, k1, tz) = bracket(&self.zs_m, r_m[2]);

        let mut out = FieldSample::default();
        for (ix, wx) in [(i0, 1.0 - tx), (i1, tx)] {
            for (iy, wy) in [(j0, 1.0 - ty), (j1, ty)] {
                for (iz, wz) in [(k0, 1.0 - tz), (k1, tz)] {
                    let w = wx * wy * wz;
                    let s = self.samples[self.idx(ix, iy, iz)];
                    for c in 0..3 {
                        out.e_vm[c] += w * s.e_vm[c];
                        out.ew_per_m[c] += w * s.ew_per_m[c];
                    }
                    out.phi_w += w * s.phi_w;
                }
            }
        }
        out
    }
}

/// A source of drift field, weighting field and weighting potential for the Shockley-Ramo
/// simulation: a COMSOL structured grid or an own FEM solution ([`fem_field::FemField`]).
pub trait FieldSource {
    fn sample(&self, r_m: [f64; 3]) -> FieldSample;
    fn is_inside(&self, r_m: [f64; 3]) -> bool;
    fn clamp_to_bounds(&self, r_m: [f64; 3]) -> [f64; 3];
    /// Fraction f in [0, 1] of the step `r_prev → r_next` (inside → outside) at which the
    /// domain boundary is crossed.
    fn boundary_fraction(&self, r_prev: [f64; 3], r_next: [f64; 3]) -> f64;
}

impl FieldSource for ComsolFieldGrid {
    fn sample(&self, r_m: [f64; 3]) -> FieldSample {
        ComsolFieldGrid::sample(self, r_m)
    }
    fn is_inside(&self, r_m: [f64; 3]) -> bool {
        ComsolFieldGrid::is_inside(self, r_m)
    }
    fn clamp_to_bounds(&self, r_m: [f64; 3]) -> [f64; 3] {
        ComsolFieldGrid::clamp_to_bounds(self, r_m)
    }
    fn boundary_fraction(&self, r_prev: [f64; 3], r_next: [f64; 3]) -> f64 {
        find_boundary_fraction(self, r_prev, r_next)
    }
}

fn bracket(axis: &[f64], val: f64) -> (usize, usize, f64) {
    if axis.len() <= 1 {
        return (0, 0, 0.0);
    }
    if val <= axis[0] {
        return (0, 0, 0.0);
    }
    let last = axis.len() - 1;
    if val >= axis[last] {
        return (last, last, 0.0);
    }
    let hi = axis.partition_point(|&x| x < val).clamp(1, last);
    let lo = hi - 1;
    let dx = axis[hi] - axis[lo];
    let t = if dx > 0.0 {
        ((val - axis[lo]) / dx).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (lo, hi, t)
}

fn compute_neg_gradient(xs: &[f64], ys: &[f64], zs: &[f64], vals: &[f64]) -> Vec<[f64; 3]> {
    let (nx, ny, nz) = (xs.len(), ys.len(), zs.len());
    let flat = |ix: usize, iy: usize, iz: usize| (ix * ny + iy) * nz + iz;
    let mut out = vec![[0.0; 3]; nx * ny * nz];

    for ix in 0..nx {
        for iy in 0..ny {
            for iz in 0..nz {
                let gx = if nx <= 1 {
                    0.0
                } else if ix == 0 {
                    (vals[flat(1, iy, iz)] - vals[flat(0, iy, iz)]) / (xs[1] - xs[0])
                } else if ix + 1 == nx {
                    (vals[flat(ix, iy, iz)] - vals[flat(ix - 1, iy, iz)]) / (xs[ix] - xs[ix - 1])
                } else {
                    (vals[flat(ix + 1, iy, iz)] - vals[flat(ix - 1, iy, iz)])
                        / (xs[ix + 1] - xs[ix - 1])
                };

                let gy = if ny <= 1 {
                    0.0
                } else if iy == 0 {
                    (vals[flat(ix, 1, iz)] - vals[flat(ix, 0, iz)]) / (ys[1] - ys[0])
                } else if iy + 1 == ny {
                    (vals[flat(ix, iy, iz)] - vals[flat(ix, iy - 1, iz)]) / (ys[iy] - ys[iy - 1])
                } else {
                    (vals[flat(ix, iy + 1, iz)] - vals[flat(ix, iy - 1, iz)])
                        / (ys[iy + 1] - ys[iy - 1])
                };

                let gz = if nz <= 1 {
                    0.0
                } else if iz == 0 {
                    (vals[flat(ix, iy, 1)] - vals[flat(ix, iy, 0)]) / (zs[1] - zs[0])
                } else if iz + 1 == nz {
                    (vals[flat(ix, iy, iz)] - vals[flat(ix, iy, iz - 1)]) / (zs[iz] - zs[iz - 1])
                } else {
                    (vals[flat(ix, iy, iz + 1)] - vals[flat(ix, iy, iz - 1)])
                        / (zs[iz + 1] - zs[iz - 1])
                };

                out[flat(ix, iy, iz)] = [-gx, -gy, -gz];
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct RamoSimConfig {
    pub deposit_pos_m: [f64; 3],
    pub edep_kev: f64,
    pub material: SemiconductorMaterial,
    pub dt_s: f64,
    pub max_time_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RamoPulseResult {
    pub times_ns: Vec<f64>,
    pub i_electron_ua: Vec<f64>,
    pub i_hole_ua: Vec<f64>,
    pub i_total_ua: Vec<f64>,
    pub n_eh_pairs: f64,
    pub electron_collection_ns: f64,
    pub hole_collection_ns: f64,
    pub integrated_charge_fc: f64,
    pub ramo_expected_charge_fc: f64,
    pub ramo_relative_error_pct: f64,
}

fn add_scaled(a: [f64; 3], b: [f64; 3], s: f64) -> [f64; 3] {
    [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s]
}

fn rk4_step<G: FieldSource + ?Sized>(
    grid: &G,
    mat: &SemiconductorMaterial,
    r: [f64; 3],
    dt: f64,
    is_electron: bool,
) -> [f64; 3] {
    let vel = |pos: [f64; 3]| mat.drift_velocity(grid.sample(pos).e_vm, is_electron);
    let k1 = vel(r);
    let k2 = vel(add_scaled(r, k1, 0.5 * dt));
    let k3 = vel(add_scaled(r, k2, 0.5 * dt));
    let k4 = vel(add_scaled(r, k3, dt));
    [
        r[0] + (dt / 6.0) * (k1[0] + 2.0 * k2[0] + 2.0 * k3[0] + k4[0]),
        r[1] + (dt / 6.0) * (k1[1] + 2.0 * k2[1] + 2.0 * k3[1] + k4[1]),
        r[2] + (dt / 6.0) * (k1[2] + 2.0 * k2[2] + 2.0 * k3[2] + k4[2]),
    ]
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn find_boundary_fraction(grid: &ComsolFieldGrid, r_prev: [f64; 3], r_next: [f64; 3]) -> f64 {
    let (lo, hi) = grid.bounds_m();
    let mut frac = 1.0_f64;
    let lens = [grid.xs_m.len(), grid.ys_m.len(), grid.zs_m.len()];
    for k in 0..3 {
        if lens[k] <= 1 {
            continue;
        }
        let d = r_next[k] - r_prev[k];
        if d.abs() < 1e-30 {
            continue;
        }
        if r_next[k] <= lo[k] {
            let f = ((lo[k] - r_prev[k]) / d).clamp(0.0, 1.0);
            frac = frac.min(f);
        } else if r_next[k] >= hi[k] {
            let f = ((hi[k] - r_prev[k]) / d).clamp(0.0, 1.0);
            frac = frac.min(f);
        }
    }
    frac
}

/// Simulates electron & hole drift via RK4 and computes Shockley-Ramo induced current `i(t)`.
/// Convention: `i(t) = -q * (v . Ew)` so `int i(t) dt = q * [Phi_w(r_final) - Phi_w(r_init)]`.
pub fn simulate_ramo_pulse<G: FieldSource + ?Sized>(
    grid: &G,
    cfg: &RamoSimConfig,
) -> Result<RamoPulseResult, String> {
    if cfg.edep_kev <= 0.0 || cfg.dt_s <= 0.0 || cfg.max_time_s <= cfg.dt_s {
        return Err("Invalid RamoSimConfig (edep_kev, dt_s, max_time_s must be positive)".into());
    }

    let n_eh = (cfg.edep_kev * 1e3) / cfg.material.pair_energy_ev;
    let q_e = -n_eh * E_CHARGE;
    let q_h = n_eh * E_CHARGE;

    let r0 = grid.clamp_to_bounds(cfg.deposit_pos_m);
    let phi_w0 = grid.sample(r0).phi_w;

    let mut re = r0;
    let mut rh = r0;
    let mut e_alive = grid.is_inside(re);
    let mut h_alive = grid.is_inside(rh);
    let mut t_e_col = 0.0_f64;
    let mut t_h_col = 0.0_f64;

    let max_steps = (cfg.max_time_s / cfg.dt_s).ceil() as usize;
    let mut times_ns = Vec::with_capacity(max_steps.min(4096) + 4);
    let mut i_e_a = Vec::with_capacity(max_steps.min(4096) + 4);
    let mut i_h_a = Vec::with_capacity(max_steps.min(4096) + 4);
    let mut i_tot_a = Vec::with_capacity(max_steps.min(4096) + 4);

    let mut total_charge_c = 0.0_f64;

    for step in 0..=max_steps {
        let t_s = (step as f64) * cfg.dt_s;
        let cur_e = if e_alive {
            let s = grid.sample(re);
            let ve = cfg.material.drift_velocity(s.e_vm, true);
            -q_e * dot3(ve, s.ew_per_m)
        } else {
            0.0
        };
        let cur_h = if h_alive {
            let s = grid.sample(rh);
            let vh = cfg.material.drift_velocity(s.e_vm, false);
            -q_h * dot3(vh, s.ew_per_m)
        } else {
            0.0
        };

        times_ns.push(t_s * 1e9);
        i_e_a.push(cur_e);
        i_h_a.push(cur_h);
        i_tot_a.push(cur_e + cur_h);

        if !e_alive && !h_alive {
            break;
        }

        // Advance electrons with exact boundary crossing fraction for charge conservation
        if e_alive {
            let next = rk4_step(grid, &cfg.material, re, cfg.dt_s, true);
            if !grid.is_inside(next) {
                let f = grid.boundary_fraction(re, next);
                let dt_eff = f * cfg.dt_s;
                let r_hit = grid.clamp_to_bounds(add_scaled(
                    re,
                    [next[0] - re[0], next[1] - re[1], next[2] - re[2]],
                    f,
                ));
                let s_mid = grid.sample([
                    0.5 * (re[0] + r_hit[0]),
                    0.5 * (re[1] + r_hit[1]),
                    0.5 * (re[2] + r_hit[2]),
                ]);
                let v_mid = cfg.material.drift_velocity(s_mid.e_vm, true);
                total_charge_c += (-q_e * dot3(v_mid, s_mid.ew_per_m)) * dt_eff;
                re = r_hit;
                t_e_col = (t_s + dt_eff) * 1e9;
                e_alive = false;
            } else {
                let s_mid = grid.sample([
                    0.5 * (re[0] + next[0]),
                    0.5 * (re[1] + next[1]),
                    0.5 * (re[2] + next[2]),
                ]);
                let v_mid = cfg.material.drift_velocity(s_mid.e_vm, true);
                total_charge_c += (-q_e * dot3(v_mid, s_mid.ew_per_m)) * cfg.dt_s;
                re = next;
                t_e_col = (t_s + cfg.dt_s) * 1e9;
            }
        }

        // Advance holes
        if h_alive {
            let next = rk4_step(grid, &cfg.material, rh, cfg.dt_s, false);
            if !grid.is_inside(next) {
                let f = grid.boundary_fraction(rh, next);
                let dt_eff = f * cfg.dt_s;
                let r_hit = grid.clamp_to_bounds(add_scaled(
                    rh,
                    [next[0] - rh[0], next[1] - rh[1], next[2] - rh[2]],
                    f,
                ));
                let s_mid = grid.sample([
                    0.5 * (rh[0] + r_hit[0]),
                    0.5 * (rh[1] + r_hit[1]),
                    0.5 * (rh[2] + r_hit[2]),
                ]);
                let v_mid = cfg.material.drift_velocity(s_mid.e_vm, false);
                total_charge_c += (-q_h * dot3(v_mid, s_mid.ew_per_m)) * dt_eff;
                rh = r_hit;
                t_h_col = (t_s + dt_eff) * 1e9;
                h_alive = false;
            } else {
                let s_mid = grid.sample([
                    0.5 * (rh[0] + next[0]),
                    0.5 * (rh[1] + next[1]),
                    0.5 * (rh[2] + next[2]),
                ]);
                let v_mid = cfg.material.drift_velocity(s_mid.e_vm, false);
                total_charge_c += (-q_h * dot3(v_mid, s_mid.ew_per_m)) * cfg.dt_s;
                rh = next;
                t_h_col = (t_s + cfg.dt_s) * 1e9;
            }
        }
    }

    // Add quiet post-pulse tail so SPICE transient sees full decay
    let last_t_ns = times_ns.last().copied().unwrap_or(0.0);
    for k in 1..=10 {
        times_ns.push(last_t_ns + (k as f64) * (cfg.dt_s * 1e9 * 4.0));
        i_e_a.push(0.0);
        i_h_a.push(0.0);
        i_tot_a.push(0.0);
    }

    let phi_we_f = grid.sample(re).phi_w;
    let phi_wh_f = grid.sample(rh).phi_w;
    let ramo_expected_c = q_e * (phi_we_f - phi_w0) + q_h * (phi_wh_f - phi_w0);
    let denom = ramo_expected_c.abs().max(1e-24);
    let rel_err_pct = (total_charge_c - ramo_expected_c).abs() / denom * 100.0;

    Ok(RamoPulseResult {
        times_ns,
        i_electron_ua: i_e_a.iter().map(|i| i * 1e6).collect(),
        i_hole_ua: i_h_a.iter().map(|i| i * 1e6).collect(),
        i_total_ua: i_tot_a.iter().map(|i| i * 1e6).collect(),
        n_eh_pairs: n_eh,
        electron_collection_ns: t_e_col,
        hole_collection_ns: t_h_col,
        integrated_charge_fc: total_charge_c * 1e15,
        ramo_expected_charge_fc: ramo_expected_c * 1e15,
        ramo_relative_error_pct: rel_err_pct,
    })
}

/// Converts a Shockley-Ramo induced current pulse into a charge-conserving SPICE `PwlPulse`.
pub fn ramo_to_pwl_pulse(ramo: &RamoPulseResult) -> PwlPulse {
    let target_q = ramo.ramo_expected_charge_fc.abs() * 1e-15;
    let n = ramo.times_ns.len();
    // Subsample if huge so SPICE PWL stays compact (~160 points max)
    let stride = (n / 160).max(1);
    let mut times_s = Vec::with_capacity(n / stride + 3);
    let mut currents_a = Vec::with_capacity(n / stride + 3);

    // Prepend 0 at t=0 for clean SPICE DC operating point
    let lead_ns = 1.0_f64;
    times_s.push(0.0);
    currents_a.push(0.0);

    for idx in (0..n).step_by(stride) {
        times_s.push((ramo.times_ns[idx] + lead_ns) * 1e-9);
        currents_a.push(ramo.i_total_ua[idx].abs() * 1e-6);
    }
    if n > 0 && !(n - 1).is_multiple_of(stride) {
        times_s.push((ramo.times_ns[n - 1] + lead_ns) * 1e-9);
        currents_a.push(ramo.i_total_ua[n - 1].abs() * 1e-6);
    }

    let raw_int: f64 = times_s
        .windows(2)
        .zip(currents_a.windows(2))
        .map(|(tw, iw)| 0.5 * (iw[0] + iw[1]) * (tw[1] - tw[0]))
        .sum();
    let scale = if raw_int > 0.0 && target_q > 0.0 {
        target_q / raw_int
    } else {
        1.0
    };
    for i in &mut currents_a {
        *i *= scale;
    }
    let verified: f64 = times_s
        .windows(2)
        .zip(currents_a.windows(2))
        .map(|(tw, iw)| 0.5 * (iw[0] + iw[1]) * (tw[1] - tw[0]))
        .sum();
    let rel_err = if target_q > 0.0 {
        (verified - target_q).abs() / target_q
    } else {
        0.0
    };

    PwlPulse {
        times_s,
        currents_a,
        target_charge_c: target_q,
        integrated_charge_c: verified,
        relative_charge_error: rel_err,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planar_si_comsol_text(d_um: f64, v_bias: f64, include_explicit_ew: bool) -> String {
        let mut s = String::new();
        s.push_str("% Model: Si_PIN_300um.mph\n% Version: COMSOL 6.4\n");
        if include_explicit_ew {
            s.push_str(
                "% X (um) Z (um) V (V) es.Ex (V/m) es.Ez (V/m) Vw (1) Ewx (1/m) Ewz (1/m)\n",
            );
        } else {
            s.push_str("% X (um) Z (um) V (V) Vw (1)\n");
        }
        let d_m = d_um * 1e-6;
        let ez_const = -v_bias / d_m;
        let ewz_const = -1.0 / d_m;
        for &x in &[0.0, 500.0] {
            for k in 0..=40 {
                let z = d_um * (k as f64) / 40.0;
                let frac = z / d_um;
                let v = v_bias * frac;
                let vw = frac;
                if include_explicit_ew {
                    s.push_str(&format!(
                        "{x:.3} {z:.3} {v:.6} 0.0 {ez_const:.6e} {vw:.6} 0.0 {ewz_const:.6e}\n"
                    ));
                } else {
                    s.push_str(&format!("{x:.3} {z:.3} {v:.6} {vw:.6}\n"));
                }
            }
        }
        s
    }

    #[test]
    fn shockley_ramo_integral_matches_weighting_potential_difference_across_depths() {
        let txt = planar_si_comsol_text(300.0, 100.0, false);
        let grid = ComsolFieldGrid::from_text(&txt).unwrap();
        assert_eq!(grid.dims(), (2, 1, 41));

        for depth_um in [50.0, 150.0, 250.0] {
            let cfg = RamoSimConfig {
                deposit_pos_m: [250e-6, 0.0, depth_um * 1e-6],
                edep_kev: 59.5,
                material: SemiconductorMaterial::silicon_300k(),
                dt_s: 0.05e-9,
                max_time_s: 50e-9,
            };
            let res = simulate_ramo_pulse(&grid, &cfg).unwrap();
            assert!(
                res.ramo_relative_error_pct < 0.5,
                "Ramo integral error too large at depth {depth_um} um: {:.3}%",
                res.ramo_relative_error_pct
            );
            let q_expected_fc = (59_500.0 / 3.62) * E_CHARGE * 1e15;
            assert!(
                (res.integrated_charge_fc.abs() - q_expected_fc).abs() / q_expected_fc < 0.005,
                "Total collected charge {:.4} fC vs expected {:.4} fC",
                res.integrated_charge_fc.abs(),
                q_expected_fc
            );

            let pwl = ramo_to_pwl_pulse(&res);
            assert!(pwl.relative_charge_error < 1e-4);
        }
    }

    #[test]
    fn czt_cdte_hpge_analytic_planar_fields_conserve_ramo_charge() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (rel, mat_key, depth_um, max_t_s, dt_s) in [
            (
                "examples/fields/czt_planar_5mm_analytic.txt",
                "czt",
                2500.0,
                25.0e-6,
                5.0e-9,
            ),
            (
                "examples/fields/cdte_planar_1mm_analytic.txt",
                "cdte",
                500.0,
                500.0e-9,
                0.2e-9,
            ),
            (
                "examples/fields/hpge_planar_10mm_analytic.txt",
                "hpge",
                5000.0,
                500.0e-9,
                0.2e-9,
            ),
        ] {
            let grid = ComsolFieldGrid::from_file(&root.join(rel)).unwrap();
            let material = SemiconductorMaterial::parse(mat_key).unwrap();
            let (lo, hi) = grid.bounds_m();
            let cfg = RamoSimConfig {
                deposit_pos_m: [0.5 * (lo[0] + hi[0]), 0.0, depth_um * 1e-6],
                edep_kev: 59.5,
                material,
                dt_s,
                max_time_s: max_t_s,
            };
            let res = simulate_ramo_pulse(&grid, &cfg).unwrap();
            assert!(
                res.ramo_relative_error_pct < 0.5,
                "{mat_key} Ramo error too high: {:.3}%",
                res.ramo_relative_error_pct
            );
        }
    }
}
