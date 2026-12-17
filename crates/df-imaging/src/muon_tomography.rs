//! Multi-angle muon scattering tomography: PoCA vertex accumulation plus
//! statistical (Poisson) EM reconstruction.
//!
//! Each measured track provides an incoming ray (`p_in`, `u_in`) and an
//! outgoing ray (`p_out`, `u_out`). [`poca_vertex`] returns the Point of
//! Closest Approach of the two rays (the muon scattering vertex estimate);
//! vertices are accumulated into a voxel histogram (Poisson counts) while the
//! incoming-ray path length per voxel gives the exposure. A multiplicative
//! Poisson EM (Richardson–Lucy style, separable Gaussian blur optional)
//! estimates the scattering density `x` from `y_k ~ Poisson(E_k (K x)_k)`.

/// Point of closest approach (mm) of the two rays `p_in + s u_in` and
/// `p_out + t u_out`; returns the midpoint of the common perpendicular.
/// Directions are normalised internally. Returns `None` when the rays are
/// (near-)parallel: `sin^2(theta) <= 1e-7` makes the vertex ill-conditioned.
pub fn poca_vertex(
    p_in: &[f64; 3],
    u_in: &[f64; 3],
    p_out: &[f64; 3],
    u_out: &[f64; 3],
) -> Option<[f64; 3]> {
    for v in p_in
        .iter()
        .chain(u_in.iter())
        .chain(p_out.iter())
        .chain(u_out.iter())
    {
        if !v.is_finite() {
            return None;
        }
    }
    let n1 = dot(u_in, u_in).sqrt();
    let n2 = dot(u_out, u_out).sqrt();
    if n1 <= 0.0 || n2 <= 0.0 {
        return None;
    }
    let u1 = [u_in[0] / n1, u_in[1] / n1, u_in[2] / n1];
    let u2 = [u_out[0] / n2, u_out[1] / n2, u_out[2] / n2];
    let b = dot(&u1, &u2);
    let sin2 = 1.0 - b * b;
    if sin2 <= 1e-7 {
        return None;
    }
    let w0 = [p_in[0] - p_out[0], p_in[1] - p_out[1], p_in[2] - p_out[2]];
    let d = dot(&u1, &w0);
    let e = dot(&u2, &w0);
    // s = (b e - d) / sin^2, t = (e + s b) (with unit directions a = c = 1)
    let s = (b * e - d) / sin2;
    let t = e + s * b;
    let q1 = [
        p_in[0] + s * u1[0],
        p_in[1] + s * u1[1],
        p_in[2] + s * u1[2],
    ];
    let q2 = [
        p_out[0] + t * u2[0],
        p_out[1] + t * u2[1],
        p_out[2] + t * u2[2],
    ];
    Some([
        0.5 * (q1[0] + q2[0]),
        0.5 * (q1[1] + q2[1]),
        0.5 * (q1[2] + q2[2]),
    ])
}

fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// PDG Highland formula for the projection of a multiple-scattering
/// distribution (radians):
/// `theta0 = 13.6 MeV / (beta c p) * z * sqrt(x / X0) * (1 + 0.038 ln(x / X0))`.
/// `beta ~ 1` is assumed (Geotrack muons). Returns 0 for non-positive input.
pub fn highland_theta0_rad(
    thickness_mm: f64,
    x0_mm: f64,
    momentum_mev_c: f64,
    charge_z: f64,
) -> f64 {
    if !thickness_mm.is_finite()
        || !x0_mm.is_finite()
        || !momentum_mev_c.is_finite()
        || thickness_mm <= 0.0
        || x0_mm <= 0.0
        || momentum_mev_c <= 0.0
    {
        return 0.0;
    }
    let xr = thickness_mm / x0_mm;
    13.6 / momentum_mev_c * charge_z.abs() * xr.sqrt() * (1.0 + 0.038 * xr.ln())
}

/// One measured muon track: incoming and outgoing ray segments.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MuonTrack {
    /// Any point on the incoming ray, mm.
    pub p_in: [f64; 3],
    /// Incoming ray direction (normalised internally), unitless.
    pub u_in: [f64; 3],
    /// Any point on the outgoing ray, mm.
    pub p_out: [f64; 3],
    /// Outgoing ray direction (normalised internally), unitless.
    pub u_out: [f64; 3],
}

/// Request for the muon scattering tomography reconstruction.
#[derive(Debug, Clone)]
pub struct MuonTomographyRequest {
    /// Voxel grid shape `[nx, ny, nz]`.
    pub dims: [usize; 3],
    /// Isotropic voxel size, mm.
    pub voxel_mm: f64,
    /// Grid origin (corner of voxel `(0,0,0)`), mm.
    pub origin_mm: [f64; 3],
    /// Measured tracks (multi-angle; invalid tracks make the call fail).
    pub tracks: Vec<MuonTrack>,
    /// Number of Poisson EM iterations.
    pub iterations: usize,
    /// Gaussian blur sigma in voxel units (0 = identity kernel).
    pub blur_sigma_vox: f64,
    /// Initial estimate (length `nx*ny*nz`, non-negative); defaults to a
    /// uniform positive image when empty.
    pub initial: Vec<f64>,
}

/// Result of a muon scattering tomography reconstruction.
#[derive(Debug, Clone)]
pub struct MuonTomographyReport {
    /// Reconstructed scattering density (EM estimate), flat row-major.
    pub density: Vec<f64>,
    /// PoCA vertex counts per voxel.
    pub counts: Vec<f64>,
    /// Incoming-ray path length (mm) per voxel (exposure).
    pub exposure: Vec<f64>,
    /// PoCA vertices inside the grid, mm.
    pub vertices: Vec<[f64; 3]>,
    /// Iterations performed.
    pub iterations: usize,
}

/// Symmetric normalised 1-D Gaussian kernel (radius `ceil(3 sigma)`); empty
/// when `sigma <= 0` (identity).
fn gaussian_kernel_1d(sigma_vox: f64) -> Vec<f64> {
    if !(sigma_vox.is_finite() && sigma_vox > 0.0) {
        return Vec::new();
    }
    let r = (3.0 * sigma_vox).ceil() as usize;
    let mut k = vec![0.0f64; 2 * r + 1];
    let mut sum = 0.0;
    for (o, v) in k.iter_mut().enumerate() {
        let d = o as f64 - r as f64;
        *v = (-(d * d) / (2.0 * sigma_vox * sigma_vox)).exp();
        sum += *v;
    }
    if sum > 0.0 {
        for v in &mut k {
            *v /= sum;
        }
    }
    k
}

/// Apply the separable blur along one axis with clamped boundaries.
fn blur_axis(field: &[f64], kernel: &[f64], dims: &[usize; 3], axis: usize) -> Vec<f64> {
    if kernel.is_empty() {
        return field.to_vec();
    }
    let r = kernel.len() / 2;
    let n = dims[axis];
    let mut out = vec![0.0f64; field.len()];
    let (sx, sy) = (dims[0], dims[1]);
    for k in 0..dims[2] {
        for j in 0..dims[1] {
            for i in 0..dims[0] {
                let idx = k * sy * sx + j * sx + i;
                let mut acc = 0.0;
                for (o, &kv) in kernel.iter().enumerate() {
                    let src = match axis {
                        0 => {
                            let ii = (i as isize + o as isize - r as isize).clamp(0, n as isize - 1)
                                as usize;
                            k * sy * sx + j * sx + ii
                        }
                        1 => {
                            let jj = (j as isize + o as isize - r as isize).clamp(0, n as isize - 1)
                                as usize;
                            k * sy * sx + jj * sx + i
                        }
                        _ => {
                            let kk = (k as isize + o as isize - r as isize).clamp(0, n as isize - 1)
                                as usize;
                            kk * sy * sx + j * sx + i
                        }
                    };
                    acc += kv * field[src];
                }
                out[idx] = acc;
            }
        }
    }
    out
}

/// Full separable blur (x, y, z passes).
fn blur3(field: &[f64], kernel: &[f64], dims: &[usize; 3]) -> Vec<f64> {
    if kernel.is_empty() {
        return field.to_vec();
    }
    let a = blur_axis(field, kernel, dims, 0);
    let b = blur_axis(&a, kernel, dims, 1);
    blur_axis(&b, kernel, dims, 2)
}

/// Ray/box slab intersection: path parameters `[t_enter, t_exit]` of the
/// half-line `p + t u`, `t >= 0`, inside the grid box; `None` if it misses.
fn ray_box_t(p: &[f64; 3], u: &[f64; 3], lo: &[f64; 3], hi: &[f64; 3]) -> Option<(f64, f64)> {
    let mut tmin = 0.0f64;
    let mut tmax = f64::INFINITY;
    for ax in 0..3 {
        if u[ax].abs() < 1e-12 {
            if p[ax] < lo[ax] || p[ax] > hi[ax] {
                return None;
            }
            continue;
        }
        let mut t1 = (lo[ax] - p[ax]) / u[ax];
        let mut t2 = (hi[ax] - p[ax]) / u[ax];
        if t1 > t2 {
            std::mem::swap(&mut t1, &mut t2);
        }
        tmin = tmin.max(t1);
        tmax = tmax.min(t2);
        if tmax < tmin {
            return None;
        }
    }
    if tmax < tmin || !tmax.is_finite() || tmin >= tmax {
        return None;
    }
    Some((tmin, tmax))
}

/// Accumulate the path length of the half-line `p + t u, t >= 0` through the
/// grid box into `exposure` (mm per voxel) by midpoint sampling.
fn accumulate_ray_exposure(
    p: &[f64; 3],
    u: &[f64; 3],
    dims: &[usize; 3],
    voxel_mm: f64,
    origin_mm: &[f64; 3],
    exposure: &mut [f64],
) {
    let hi = [
        origin_mm[0] + dims[0] as f64 * voxel_mm,
        origin_mm[1] + dims[1] as f64 * voxel_mm,
        origin_mm[2] + dims[2] as f64 * voxel_mm,
    ];
    let (t0, t1) = match ray_box_t(p, u, origin_mm, &hi) {
        Some(v) => v,
        None => return,
    };
    let len = t1 - t0;
    let step = 0.5 * voxel_mm;
    let n_steps = (((len / step).ceil() as usize).clamp(1, 1 << 16)) as f64;
    let dt = len / n_steps;
    for m in 0..n_steps as usize {
        let t = t0 + (m as f64 + 0.5) * dt;
        let c = [p[0] + t * u[0], p[1] + t * u[1], p[2] + t * u[2]];
        let i = (((c[0] - origin_mm[0]) / voxel_mm).floor() as usize).min(dims[0] - 1);
        let j = (((c[1] - origin_mm[1]) / voxel_mm).floor() as usize).min(dims[1] - 1);
        let k = (((c[2] - origin_mm[2]) / voxel_mm).floor() as usize).min(dims[2] - 1);
        exposure[k * dims[1] * dims[0] + j * dims[0] + i] += dt;
    }
}

/// PoCA vertex accumulation + Poisson EM scattering-density reconstruction.
///
/// Data model: `y_k ~ Poisson(E_k (K x)_k)` with `y` the PoCA vertex counts,
/// `E` the incoming-ray exposure and `K` a separable Gaussian blur. The
/// multiplicative EM update is `x_j <- x_j * sum_k K_kj y_k/(Kx)_k /
/// sum_k K_kj E_k`; with `K = I` this converges to the Poisson MLE `y/E`.
pub fn muon_scattering_tomography(
    req: &MuonTomographyRequest,
) -> Result<MuonTomographyReport, String> {
    let dims = req.dims;
    if dims.contains(&0) {
        return Err("grid dims must be > 0".into());
    }
    if !req.voxel_mm.is_finite() || req.voxel_mm <= 0.0 {
        return Err("voxel_mm must be finite and > 0".into());
    }
    if req.origin_mm.iter().any(|v| !v.is_finite()) {
        return Err("origin contains NaN/inf".into());
    }
    if req.iterations == 0 {
        return Err("iterations must be > 0".into());
    }
    if req.tracks.is_empty() {
        return Err("tracks must not be empty".into());
    }
    let n_vox = dims[0] * dims[1] * dims[2];
    let hi = [
        req.origin_mm[0] + dims[0] as f64 * req.voxel_mm,
        req.origin_mm[1] + dims[1] as f64 * req.voxel_mm,
        req.origin_mm[2] + dims[2] as f64 * req.voxel_mm,
    ];

    // PoCA counts + exposure
    let mut counts = vec![0.0f64; n_vox];
    let mut exposure = vec![0.0f64; n_vox];
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    for tr in &req.tracks {
        for v in tr
            .p_in
            .iter()
            .chain(tr.u_in.iter())
            .chain(tr.p_out.iter())
            .chain(tr.u_out.iter())
        {
            if !v.is_finite() {
                return Err("track contains NaN/inf".into());
            }
        }
        accumulate_ray_exposure(
            &tr.p_in,
            &tr.u_in,
            &dims,
            req.voxel_mm,
            &req.origin_mm,
            &mut exposure,
        );
        if let Some(v) = poca_vertex(&tr.p_in, &tr.u_in, &tr.p_out, &tr.u_out) {
            let inside = (0..3).all(|ax| v[ax] >= req.origin_mm[ax] && v[ax] <= hi[ax]);
            if inside {
                let i = (((v[0] - req.origin_mm[0]) / req.voxel_mm) as usize).min(dims[0] - 1);
                let j = (((v[1] - req.origin_mm[1]) / req.voxel_mm) as usize).min(dims[1] - 1);
                let k = (((v[2] - req.origin_mm[2]) / req.voxel_mm) as usize).min(dims[2] - 1);
                counts[k * dims[1] * dims[0] + j * dims[0] + i] += 1.0;
                vertices.push(v);
            }
        }
    }

    // initial estimate
    let mut x = if req.initial.is_empty() {
        let total_y: f64 = counts.iter().sum();
        let total_e: f64 = exposure.iter().sum();
        let uniform = if total_e > 0.0 {
            total_y / total_e
        } else {
            0.0
        };
        vec![uniform; n_vox]
    } else {
        if req.initial.len() != n_vox {
            return Err("initial image length mismatch".into());
        }
        req.initial.clone()
    };
    for &v in &x {
        if !v.is_finite() || v < 0.0 {
            return Err("initial image must be finite and >= 0".into());
        }
    }

    // Poisson EM (Richardson–Lucy style)
    let kernel = gaussian_kernel_1d(req.blur_sigma_vox);
    let eps = 1e-300f64;
    for _ in 0..req.iterations {
        let kx = blur3(&x, &kernel, &dims);
        let mut ratio = vec![0.0f64; n_vox];
        for k in 0..n_vox {
            if kx[k] > eps && counts[k] > 0.0 {
                ratio[k] = counts[k] / kx[k];
            }
        }
        let num = blur3(&ratio, &kernel, &dims);
        let den = blur3(&exposure, &kernel, &dims);
        for j in 0..n_vox {
            if den[j] > 0.0 {
                x[j] *= num[j] / den[j];
            }
        }
    }

    Ok(MuonTomographyReport {
        density: x,
        counts,
        exposure,
        vertices,
        iterations: req.iterations,
    })
}
