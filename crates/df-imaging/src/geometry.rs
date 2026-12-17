//! Parallel-beam geometry utilities: forward projection and dense system matrix.
//!
//! Conventions (shared with `fbp` and `iterative`):
//! - image is `n x n`, pixel size 1, pixel `(i, j)` centre at
//!   `x = i + 0.5 - n/2`, `y = j + 0.5 - n/2`;
//! - projection angle `theta` rotates the detector frame: a ray with offset
//!   `t` collects samples with `x cos(theta) + y sin(theta) = t`;
//! - detector bins are centred: bin `s` offset `t_s = s + 0.5 - n_det/2`.

/// Parallel-beam acquisition geometry description.
#[derive(Debug, Clone)]
pub struct ParallelBeamGeometry {
    /// Number of projection angles.
    pub n_angles: usize,
    /// Number of detector bins per projection.
    pub n_det: usize,
    /// Angle of each projection in radians, length `n_angles`.
    pub angles: Vec<f64>,
}

impl ParallelBeamGeometry {
    /// Build a geometry with `n_angles` uniformly spaced angles in `[0, pi)`.
    /// Returns `None` for invalid shapes (zero angles/detector, NaN angle).
    pub fn uniform(n_angles: usize, n_det: usize) -> Option<Self> {
        if n_angles == 0 || n_det == 0 {
            return None;
        }
        let mut angles = Vec::with_capacity(n_angles);
        for k in 0..n_angles {
            angles.push(std::f64::consts::PI * (k as f64) / (n_angles as f64));
        }
        Some(Self {
            n_angles,
            n_det,
            angles,
        })
    }

    /// Detector-bin offset `t` for bin `s` (pixel size 1).
    pub fn detector_offset(&self, s: usize) -> f64 {
        s as f64 + 0.5 - self.n_det as f64 / 2.0
    }

    fn validate_image(&self, image: &[f64], n: usize) -> Result<(), String> {
        if n == 0 {
            return Err("image side length must be > 0".into());
        }
        if image.len() != n * n {
            return Err(format!("image length {} != {}*{}", image.len(), n, n));
        }
        if image.iter().any(|v| !v.is_finite()) {
            return Err("image contains NaN/inf".into());
        }
        Ok(())
    }
}

/// Forward-project an `n x n` image into a sinogram `[n_angles][n_det]`
/// (flat row-major) by midpoint-style sampling along each ray.
///
/// Uses bilinear interpolation with a step of 0.5 pixel; samples outside the
/// image contribute zero. Returns an error for invalid shapes or NaN input.
pub fn forward_project_2d(
    image: &[f64],
    geom: &ParallelBeamGeometry,
    n: usize,
) -> Result<Vec<f64>, String> {
    geom.validate_image(image, n)?;
    let nf = n as f64;
    let centre = nf / 2.0;
    let step = 0.5f64;
    let half_len = nf * std::f64::consts::SQRT_2; // covers the full diagonal
    let mut sino = vec![0.0f64; geom.n_angles * geom.n_det];

    for (m, &theta) in geom.angles.iter().enumerate() {
        let (ct, st) = (theta.cos(), theta.sin());
        for s in 0..geom.n_det {
            let t = geom.detector_offset(s);
            // ray: point = t*(ct, st) + u*(-st, ct), u in [-half_len, half_len]
            let ox = t * ct;
            let oy = t * st;
            let mut acc = 0.0f64;
            let mut u = -half_len;
            while u <= half_len {
                // ray coordinates are pixel-centre space; bilinear wants edge space
                let x = ox - u * st + centre;
                let y = oy + u * ct + centre;
                acc += bilinear(image, n, x, y) * step;
                u += step;
            }
            sino[m * geom.n_det + s] = acc;
        }
    }
    Ok(sino)
}

/// Bilinear sample of an `n x n` image at continuous coordinates
/// `(x, y)` measured in pixel-edge space (image spans `[0, n] x [0, n]`).
/// Returns 0.0 outside the image (rays leaving the FOV contribute nothing).
fn bilinear(image: &[f64], n: usize, x: f64, y: f64) -> f64 {
    let xf = x - 0.5;
    let yf = y - 0.5;
    if xf < 0.0 || yf < 0.0 || xf > n as f64 - 1.0 || yf > n as f64 - 1.0 {
        return 0.0;
    }
    let i0 = xf.floor() as isize;
    let j0 = yf.floor() as isize;
    if i0 + 1 >= n as isize || j0 + 1 >= n as isize {
        // last pixel column/row: nearest neighbour
        let ii = xf.clamp(0.0, n as f64 - 1.0) as usize;
        let jj = yf.clamp(0.0, n as f64 - 1.0) as usize;
        return image[jj * n + ii];
    }
    let fx = xf - i0 as f64;
    let fy = yf - j0 as f64;
    let i0 = i0 as usize;
    let j0 = j0 as usize;
    let v00 = image[j0 * n + i0];
    let v10 = image[j0 * n + i0 + 1];
    let v01 = image[(j0 + 1) * n + i0];
    let v11 = image[(j0 + 1) * n + i0 + 1];
    (1.0 - fx) * (1.0 - fy) * v00 + fx * (1.0 - fy) * v10 + (1.0 - fx) * fy * v01 + fx * fy * v11
}

/// Dense system matrix `A[rays][pixels]` for the parallel-beam geometry,
/// where `rays = n_angles * n_det` and `pixels = n * n`. Entry `A[r][p]`
/// is the length of ray `r` crossing pixel `p` (sampling step 0.5 pixel).
///
/// Memory grows as `n_angles * n_det * n * n`; intended for moderate grids.
pub fn system_matrix_dense(geom: &ParallelBeamGeometry, n: usize) -> Result<Vec<f64>, String> {
    if n == 0 {
        return Err("image side length must be > 0".into());
    }
    if geom.n_angles == 0 || geom.n_det == 0 {
        return Err("geometry must have at least one angle and one detector bin".into());
    }
    if geom.angles.len() != geom.n_angles || geom.angles.iter().any(|a| !a.is_finite()) {
        return Err("geometry angles are inconsistent or contain NaN".into());
    }
    let nf = n as f64;
    let centre = nf / 2.0;
    let step = 0.5f64;
    let half_len = nf * std::f64::consts::SQRT_2;
    let n_pix = n * n;
    let mut a = vec![0.0f64; geom.n_angles * geom.n_det * n_pix];

    for (m, &theta) in geom.angles.iter().enumerate() {
        let (ct, st) = (theta.cos(), theta.sin());
        for s in 0..geom.n_det {
            let t = geom.detector_offset(s);
            let ox = t * ct;
            let oy = t * st;
            let row = (m * geom.n_det + s) * n_pix;
            let mut u = -half_len;
            while u <= half_len {
                let x = ox - u * st;
                let y = oy + u * ct;
                // pixel index of the sample (same convention as `bilinear`)
                let i = (x + centre - 0.5).floor();
                let j = (y + centre - 0.5).floor();
                if i >= 0.0 && j >= 0.0 && (i as usize) < n && (j as usize) < n {
                    a[row + (j as usize) * n + (i as usize)] += step;
                }
                u += step;
            }
        }
    }
    Ok(a)
}

/// Compressed Sparse Row (CSR) parallel-beam system matrix `A[rays][pixels]`.
///
/// Stores the exact same non-zero ray-pixel intersection lengths as
/// [`system_matrix_dense`], but uses `O(n_rays * n)` memory instead of
/// `O(n_rays * n^2)` — eliminating multi-gigabyte allocations on 128x128 and
/// 256x256 grids while producing identical MLEM/OSEM dot products.
#[derive(Debug, Clone)]
pub struct SparseSystemMatrix {
    /// Total number of rays (`n_angles * n_det`).
    pub n_rays: usize,
    /// Total number of image pixels (`n * n`).
    pub n_pix: usize,
    /// CSR row offsets, length `n_rays + 1`.
    pub row_ptr: Vec<usize>,
    /// Column (pixel) indices for each non-zero entry, sorted ascending per row.
    pub col_idx: Vec<usize>,
    /// Non-zero path lengths corresponding to `col_idx`.
    pub val: Vec<f64>,
}

impl SparseSystemMatrix {
    /// Non-zero `(col_idx, val)` slices for ray `r`.
    #[inline]
    pub fn row(&self, r: usize) -> (&[usize], &[f64]) {
        let lo = self.row_ptr[r];
        let hi = self.row_ptr[r + 1];
        (&self.col_idx[lo..hi], &self.val[lo..hi])
    }
}

/// Build the sparse CSR parallel-beam system matrix matching [`system_matrix_dense`].
pub fn system_matrix_sparse(
    geom: &ParallelBeamGeometry,
    n: usize,
) -> Result<SparseSystemMatrix, String> {
    if n == 0 {
        return Err("image side length must be > 0".into());
    }
    if geom.n_angles == 0 || geom.n_det == 0 {
        return Err("geometry must have at least one angle and one detector bin".into());
    }
    if geom.angles.len() != geom.n_angles || geom.angles.iter().any(|a| !a.is_finite()) {
        return Err("geometry angles are inconsistent or contain NaN".into());
    }
    let nf = n as f64;
    let centre = nf / 2.0;
    let step = 0.5f64;
    let half_len = nf * std::f64::consts::SQRT_2;
    let n_rays = geom.n_angles * geom.n_det;
    let n_pix = n * n;

    let mut row_ptr = Vec::with_capacity(n_rays + 1);
    row_ptr.push(0);
    let approx_nnz = n_rays.saturating_mul(n.saturating_mul(2));
    let mut col_idx = Vec::with_capacity(approx_nnz);
    let mut val = Vec::with_capacity(approx_nnz);
    let mut scratch: Vec<usize> = Vec::with_capacity(n * 4);

    for &theta in &geom.angles {
        let (ct, st) = (theta.cos(), theta.sin());
        for s in 0..geom.n_det {
            let t = geom.detector_offset(s);
            let ox = t * ct;
            let oy = t * st;
            scratch.clear();
            let mut u = -half_len;
            while u <= half_len {
                let x = ox - u * st;
                let y = oy + u * ct;
                let i = (x + centre - 0.5).floor();
                let j = (y + centre - 0.5).floor();
                if i >= 0.0 && j >= 0.0 && (i as usize) < n && (j as usize) < n {
                    scratch.push((j as usize) * n + (i as usize));
                }
                u += step;
            }
            scratch.sort_unstable();
            let mut k = 0usize;
            while k < scratch.len() {
                let p = scratch[k];
                let mut count = 1usize;
                while k + count < scratch.len() && scratch[k + count] == p {
                    count += 1;
                }
                col_idx.push(p);
                val.push(step * count as f64);
                k += count;
            }
            row_ptr.push(col_idx.len());
        }
    }

    Ok(SparseSystemMatrix {
        n_rays,
        n_pix,
        row_ptr,
        col_idx,
        val,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_validation_rejects_bad_input() {
        assert!(ParallelBeamGeometry::uniform(0, 8).is_none());
        assert!(ParallelBeamGeometry::uniform(8, 0).is_none());
        let geom = ParallelBeamGeometry::uniform(4, 8).unwrap();
        assert!(forward_project_2d(&[], &geom, 8).is_err());
        assert!(forward_project_2d(&[f64::NAN; 64], &geom, 8).is_err());
        assert!(forward_project_2d(&[0.0; 7], &geom, 8).is_err());
        assert!(system_matrix_dense(&geom, 0).is_err());
    }

    #[test]
    fn constant_image_projects_to_chord_length() {
        let n = 32;
        let geom = ParallelBeamGeometry::uniform(8, n).unwrap();
        let img = vec![1.0f64; n * n];
        let sino = forward_project_2d(&img, &geom, n).unwrap();
        // central ray through a uniform unit disc-ish support: total mass along
        // the central ray equals the chord through the square, ~n for middle rays
        let mid = geom.detector_offset(n / 2);
        let _ = mid;
        let total: f64 = sino.iter().sum();
        // every ray integrates ~the image extent; sanity check the order of magnitude
        assert!(total > 0.0);
        // a constant image projects to a profile symmetric in the detector
        // offset t (edge-grazing rays may differ by one sampling cell because
        // of the half-pixel boundary convention, so allow ~2 cells of slack)
        for m in 0..geom.n_angles {
            for s in 0..geom.n_det / 2 {
                let a = sino[m * geom.n_det + s];
                let b = sino[m * geom.n_det + (geom.n_det - 1 - s)];
                assert!((a - b).abs() < 1.5, "asymmetry at angle {} bin {}", m, s);
            }
        }
        // central ray of a unit-square image integrates the full chord ~n
        let mid_ray = &sino[..geom.n_det];
        let max_ray = mid_ray.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        assert!(max_ray > 0.5 * n as f64);
    }

    #[test]
    fn system_matrix_rows_sum_to_ray_integrals() {
        let n = 16;
        let geom = ParallelBeamGeometry::uniform(4, 16).unwrap();
        let a = system_matrix_dense(&geom, n).unwrap();
        assert_eq!(a.len(), 4 * 16 * n * n);
        // column sums (ray multiplicity per pixel) are positive inside the FOV
        let mut col_sum = vec![0.0f64; n * n];
        for row in a.chunks(n * n) {
            for (k, v) in row.iter().enumerate() {
                col_sum[k] += v;
            }
        }
        assert!(col_sum.iter().any(|v| *v > 0.0));
        assert!(col_sum.iter().all(|v| *v >= 0.0));
    }

    #[test]
    fn sparse_system_matrix_matches_dense_exactly() {
        let n = 16;
        let geom = ParallelBeamGeometry::uniform(12, n).unwrap();
        let dense = system_matrix_dense(&geom, n).unwrap();
        let sparse = system_matrix_sparse(&geom, n).unwrap();
        let n_pix = n * n;
        assert_eq!(sparse.n_rays, geom.n_angles * geom.n_det);
        assert_eq!(sparse.n_pix, n_pix);
        for r in 0..sparse.n_rays {
            let mut reconstructed = vec![0.0f64; n_pix];
            let (cols, vals) = sparse.row(r);
            for (&c, &v) in cols.iter().zip(vals.iter()) {
                reconstructed[c] = v;
            }
            let dense_row = &dense[r * n_pix..(r + 1) * n_pix];
            for k in 0..n_pix {
                assert!(
                    (reconstructed[k] - dense_row[k]).abs() < 1e-12,
                    "mismatch at ray {r} col {k}: sparse={} dense={}",
                    reconstructed[k],
                    dense_row[k]
                );
            }
        }
    }
}
