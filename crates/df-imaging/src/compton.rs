//! Compton camera cone back-projection with list-mode LM-MLEM.
//!
//! Each list-mode event is a Compton cone: the incident photon of energy
//! `e_in` scatters at the scatter detector and the scattered photon of energy
//! `e_out` is absorbed downstream. The scatter angle follows from the Compton
//! formula, and the set of possible source positions for one event is the cone
//! surface with apex at the scatter point, axis along the absorber → scatter
//! direction (the reversed scattered-photon direction, pointing back towards
//! the source side) and half-opening angle [`compton_scatter_angle_rad`].
//!
//! Every cone is blurred by an angular uncertainty `angular_sigma_rad`
//! (detector energy resolution plus Doppler broadening of the annihilating /
//! binding electrons; see [`cone_angle_sigma_rad`] and
//! [`doppler_broadening_sigma_kev`]) and reconstruction runs a sparse
//! list-mode MLEM (LM-MLEM) on the voxel grid.

/// Electron rest energy in keV.
pub const ELECTRON_REST_ENERGY_KEV: f64 = 510.998_95;

/// One list-mode Compton event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComptonEvent {
    /// First interaction (Compton scatter) position, mm.
    pub scatter: [f64; 3],
    /// Second interaction (photoabsorption) position, mm.
    pub absorber: [f64; 3],
    /// Incident photon energy, keV.
    pub e_in_kev: f64,
    /// Scattered-photon energy (== energy absorbed downstream), keV.
    pub e_out_kev: f64,
    /// List-mode weight (counts) of the event.
    pub weight: f64,
}

/// Validate one event; rejects NaN/inf positions or energies, non-positive
/// energies, `e_out > e_in`, negative weights and a degenerate cone axis.
fn validate_event(e: &ComptonEvent) -> Result<(), String> {
    for v in e.scatter.iter().chain(e.absorber.iter()) {
        if !v.is_finite() {
            return Err("event position contains NaN/inf".into());
        }
    }
    if !e.e_in_kev.is_finite() || !e.e_out_kev.is_finite() || !e.weight.is_finite() {
        return Err("event energies/weight contain NaN/inf".into());
    }
    if e.e_in_kev <= 0.0 || e.e_out_kev <= 0.0 {
        return Err("event energies must be > 0".into());
    }
    if e.e_out_kev > e.e_in_kev {
        return Err("scattered energy exceeds incident energy".into());
    }
    if e.weight < 0.0 {
        return Err("event weight must be >= 0".into());
    }
    let d = [
        e.absorber[0] - e.scatter[0],
        e.absorber[1] - e.scatter[1],
        e.absorber[2] - e.scatter[2],
    ];
    let norm2: f64 = d.iter().map(|v| v * v).sum();
    if !norm2.is_finite() || norm2 <= 0.0 {
        return Err("scatter and absorber coincide (degenerate cone axis)".into());
    }
    Ok(())
}

/// Compton scatter angle (rad) from the incident and scattered photon energies
/// (keV): `cos(theta) = 1 - m_e c^2 (1/e_out - 1/e_in)`.
/// Errors on non-positive energies, `e_out > e_in` (`cos(theta) > 1`), or
/// below-Compton-edge energies (`cos(theta) < -1`).
pub fn compton_scatter_angle_rad(e_in_kev: f64, e_out_kev: f64) -> Result<f64, String> {
    if !e_in_kev.is_finite() || !e_out_kev.is_finite() || e_in_kev <= 0.0 || e_out_kev <= 0.0 {
        return Err("energies must be finite and > 0".into());
    }
    if e_out_kev > e_in_kev {
        return Err("scattered energy exceeds incident energy".into());
    }
    let cos_t = 1.0 - ELECTRON_REST_ENERGY_KEV * (1.0 / e_out_kev - 1.0 / e_in_kev);
    if !(-1.0 - 1e-12..=1.0 + 1e-12).contains(&cos_t) {
        return Err(format!(
            "kinematically forbidden Compton scatter: cos(theta) = {cos_t:.6} outside [-1, 1]"
        ));
    }
    Ok(cos_t.clamp(-1.0, 1.0).acos())
}

/// Angular uncertainty (rad) of the cone half-opening angle propagated from the
/// energy resolution of both energy measurements:
/// `sigma_theta = m_e c^2 * sqrt((s_out/e_out^2)^2 + (s_in/e_in^2)^2) / sin(theta)`.
/// Grows without bound as `theta -> 0` (forward-peaked cones are ill-conditioned).
pub fn cone_angle_sigma_rad(
    e_in_kev: f64,
    e_out_kev: f64,
    sigma_e_in_kev: f64,
    sigma_e_out_kev: f64,
) -> f64 {
    if !e_in_kev.is_finite()
        || !e_out_kev.is_finite()
        || e_in_kev <= 0.0
        || e_out_kev <= 0.0
        || e_out_kev > e_in_kev
    {
        return f64::INFINITY;
    }
    let cos_t = 1.0 - ELECTRON_REST_ENERGY_KEV * (1.0 / e_out_kev - 1.0 / e_in_kev);
    let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
    if sin_t <= 1e-12 {
        return f64::INFINITY;
    }
    let d_cos = ELECTRON_REST_ENERGY_KEV
        * ((sigma_e_out_kev / (e_out_kev * e_out_kev)).powi(2)
            + (sigma_e_in_kev / (e_in_kev * e_in_kev)).powi(2))
        .sqrt();
    d_cos / sin_t
}

/// Order-of-magnitude Doppler broadening of the annihilation line (keV) from
/// the momentum spread of the annihilating electrons: the line is broadened by
/// `~ p_e c`, i.e. by the electron momentum expressed in keV/c.
pub fn doppler_broadening_sigma_kev(electron_momentum_kev_c: f64) -> f64 {
    electron_momentum_kev_c.abs()
}

/// Request for the Compton cone LM-MLEM reconstruction.
#[derive(Debug, Clone)]
pub struct ComptonConeRequest {
    /// Voxel grid shape `[nx, ny, nz]`.
    pub dims: [usize; 3],
    /// Isotropic voxel size, mm.
    pub voxel_mm: f64,
    /// Grid origin (corner of voxel `(0,0,0)`), mm.
    pub origin_mm: [f64; 3],
    /// List-mode events (invalid events make the call fail).
    pub events: Vec<ComptonEvent>,
    /// Number of LM-MLEM iterations.
    pub iterations: usize,
    /// Angular uncertainty (rad) used to blur every cone. Combine the detector
    /// energy resolution and the Doppler broadening before calling, e.g. via
    /// [`cone_angle_sigma_rad`] and [`doppler_broadening_sigma_kev`].
    pub angular_sigma_rad: f64,
    /// Initial estimate (length `nx*ny*nz`, non-negative); defaults to a
    /// uniform positive image when empty.
    pub initial: Vec<f64>,
}

/// Result of a Compton cone LM-MLEM reconstruction.
#[derive(Debug, Clone)]
pub struct ComptonConeReport {
    /// Reconstructed activity, flat `[nx*ny*nz]` row-major (`x` fastest).
    pub image: Vec<f64>,
    /// Iterations performed.
    pub iterations: usize,
    /// Total reconstructed activity.
    pub total_activity: f64,
    /// Total list-mode weight of the accepted events.
    pub total_weight: f64,
}

/// Validate the shared grid description.
fn validate_grid(dims: &[usize; 3], voxel_mm: f64, origin_mm: &[f64; 3]) -> Result<(), String> {
    if dims.contains(&0) {
        return Err("grid dims must be > 0".into());
    }
    if !voxel_mm.is_finite() || voxel_mm <= 0.0 {
        return Err("voxel_mm must be finite and > 0".into());
    }
    if origin_mm.iter().any(|v| !v.is_finite()) {
        return Err("origin contains NaN/inf".into());
    }
    Ok(())
}

/// Centre of voxel `(i, j, k)` in mm (grid convention shared with `geometry`).
fn voxel_centre(origin_mm: &[f64; 3], voxel_mm: f64, i: usize, j: usize, k: usize) -> [f64; 3] {
    [
        origin_mm[0] + (i as f64 + 0.5) * voxel_mm,
        origin_mm[1] + (j as f64 + 0.5) * voxel_mm,
        origin_mm[2] + (k as f64 + 0.5) * voxel_mm,
    ]
}

/// Sparse per-event cone back-projection rows: for every event, the `(voxel,
/// weight)` pairs whose angular residual to the cone surface is within
/// `4 * angular_sigma_rad` (plus a small floor so that `sigma == 0` keeps only
/// the exact cone members). Weights are Gaussian in the angular residual.
fn cone_system_rows(
    events: &[ComptonEvent],
    dims: &[usize; 3],
    voxel_mm: f64,
    origin_mm: &[f64; 3],
    angular_sigma_rad: f64,
) -> Result<Vec<Vec<(usize, f64)>>, String> {
    if !(angular_sigma_rad.is_finite() && angular_sigma_rad >= 0.0) {
        return Err("angular_sigma_rad must be finite and >= 0".into());
    }
    let cutoff = 4.0 * angular_sigma_rad + 1e-9;
    let two_sigma2 = if angular_sigma_rad > 0.0 {
        2.0 * angular_sigma_rad * angular_sigma_rad
    } else {
        0.0
    };
    let mut rows: Vec<Vec<(usize, f64)>> = Vec::with_capacity(events.len());
    for e in events {
        validate_event(e)?;
        let theta = compton_scatter_angle_rad(e.e_in_kev, e.e_out_kev)?;
        // Cone axis points from the absorber back through the scatter point, i.e.
        // along the reversed scattered-photon direction. The incident photon
        // travelled source -> scatter, so the angle between (source - scatter)
        // and (scatter - absorber) is the Compton scatter angle theta.
        let axis = [
            e.scatter[0] - e.absorber[0],
            e.scatter[1] - e.absorber[1],
            e.scatter[2] - e.absorber[2],
        ];
        let axis_len = axis.iter().map(|v| v * v).sum::<f64>().sqrt();
        let axis = [axis[0] / axis_len, axis[1] / axis_len, axis[2] / axis_len];
        let mut row: Vec<(usize, f64)> = Vec::new();
        for k in 0..dims[2] {
            for j in 0..dims[1] {
                for i in 0..dims[0] {
                    let c = voxel_centre(origin_mm, voxel_mm, i, j, k);
                    let vx = c[0] - e.scatter[0];
                    let vy = c[1] - e.scatter[1];
                    let vz = c[2] - e.scatter[2];
                    let r2 = vx * vx + vy * vy + vz * vz;
                    if r2 <= 0.0 {
                        continue;
                    }
                    let cos_a = (vx * axis[0] + vy * axis[1] + vz * axis[2]) / r2.sqrt();
                    let alpha = cos_a.clamp(-1.0, 1.0).acos();
                    let res = alpha - theta;
                    if res.abs() <= cutoff {
                        let w = if two_sigma2 > 0.0 {
                            e.weight * (-(res * res) / two_sigma2).exp()
                        } else {
                            e.weight
                        };
                        row.push((k * dims[0] * dims[1] + j * dims[0] + i, w));
                    }
                }
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

/// One-pass weighted cone back-projection image (no iteration): each event
/// deposits its weight on every voxel inside the (blurred) cone band.
pub fn compton_cone_backprojection(
    events: &[ComptonEvent],
    dims: &[usize; 3],
    voxel_mm: f64,
    origin_mm: &[f64; 3],
    angular_sigma_rad: f64,
) -> Result<Vec<f64>, String> {
    validate_grid(dims, voxel_mm, origin_mm)?;
    let rows = cone_system_rows(events, dims, voxel_mm, origin_mm, angular_sigma_rad)?;
    let n_vox = dims[0] * dims[1] * dims[2];
    let mut image = vec![0.0f64; n_vox];
    for row in &rows {
        for &(vox, w) in row {
            image[vox] += w;
        }
    }
    Ok(image)
}

/// List-mode MLEM (LM-MLEM) reconstruction on the blurred Compton cone system.
///
/// Update: `x_j <- x_j * (1/S_j) * sum_i w_ij y_i / (A x)_i`, with sparse
/// rows `w_ij` (Gaussian in the angular residual, cutoff `4 sigma`),
/// list-mode data `y_i = weight_i`, and geometric system sensitivity `S_j`.
/// Following Parra & Barrett (1998), `S_j` must be the detector's geometric
/// detection sensitivity rather than the data-dependent back-projection
/// `sum_{i in data} w_ij` (which would cancel cone intersections on a point
/// source and cause stagnation). Here a uniform isotropic FOV sensitivity
/// (`S_j = 1.0` on supported voxels) is used, which preserves non-negativity,
/// conserves `total_activity == total_weight`, and concentrates point sources.
/// Returns an error for invalid grids, degenerate events or a bad initial
/// estimate; never panics.
pub fn compton_cone_lm_mlem(req: &ComptonConeRequest) -> Result<ComptonConeReport, String> {
    validate_grid(&req.dims, req.voxel_mm, &req.origin_mm)?;
    if req.iterations == 0 {
        return Err("iterations must be > 0".into());
    }
    if req.events.is_empty() {
        return Err("events must not be empty".into());
    }
    let n_vox = req.dims[0] * req.dims[1] * req.dims[2];
    let rows = cone_system_rows(
        &req.events,
        &req.dims,
        req.voxel_mm,
        &req.origin_mm,
        req.angular_sigma_rad,
    )?;

    // Uniform geometric system sensitivity S_j = 1.0 on voxels touched by at
    // least one cone (and 0.0 outside the measured support).
    let mut supported = vec![false; n_vox];
    for row in &rows {
        for &(vox, w) in row {
            if w > 0.0 {
                supported[vox] = true;
            }
        }
    }
    let sens: Vec<f64> = supported
        .iter()
        .map(|&s| if s { 1.0 } else { 0.0 })
        .collect();

    // initial estimate
    let mut x = if req.initial.is_empty() {
        let total_w: f64 = req.events.iter().map(|e| e.weight).sum();
        let total_s: f64 = sens.iter().sum();
        let uniform = if total_s > 0.0 {
            total_w / total_s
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

    // LM-MLEM iterations
    let mut num = vec![0.0f64; n_vox];
    for _ in 0..req.iterations {
        num.iter_mut().for_each(|v| *v = 0.0);
        for (ei, row) in rows.iter().enumerate() {
            let y = req.events[ei].weight;
            let fp: f64 = row.iter().map(|&(vox, w)| w * x[vox]).sum();
            let ratio = if fp > 0.0 { y / fp } else { 0.0 };
            for &(vox, w) in row {
                num[vox] += w * ratio;
            }
        }
        for j in 0..n_vox {
            if sens[j] > 0.0 {
                x[j] *= num[j] / sens[j];
            } else {
                x[j] = 0.0;
            }
        }
    }

    let total_activity: f64 = x.iter().sum();
    let total_weight: f64 = req.events.iter().map(|e| e.weight).sum();
    Ok(ComptonConeReport {
        image: x,
        iterations: req.iterations,
        total_activity,
        total_weight,
    })
}
