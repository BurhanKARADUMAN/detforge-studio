//! Iterative reconstruction engines: MLEM and OSEM.
//!
//! Both engines work on the dense parallel-beam system matrix produced by
//! [`crate::geometry::system_matrix_dense`]. MLEM uses all rays every
//! iteration; OSEM splits the rays into contiguous subsets and performs one
//! partial MLEM update per subset (one OSEM iteration = one pass over all
//! subsets).

/// Iterative algorithm selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IterativeMethod {
    /// Maximum-likelihood expectation maximisation (all rays per iteration).
    Mlem,
    /// Ordered-subset EM (rays split into contiguous subsets).
    Osem,
}

/// Request description for the iterative engines.
#[derive(Debug, Clone)]
pub struct IterativeRequest {
    /// Reconstruction side length in pixels (`n x n` image).
    pub n: usize,
    /// Geometry describing angles and detector bins.
    pub geom: crate::geometry::ParallelBeamGeometry,
    /// Measured data, flat `[n_angles][n_det]`. For emission data this is
    /// the ray-sum sinogram `y = A x`; for transmission data pass
    /// `-log(measured/blank)`.
    pub data: Vec<f64>,
    /// Algorithm.
    pub method: IterativeMethod,
    /// Number of iterations.
    pub iterations: usize,
    /// Number of ray subsets for OSEM (ignored by MLEM). Must divide the
    /// total ray count evenly when > 1.
    pub n_subsets: usize,
    /// Initial estimate; defaults to a uniform `data_total / pixel_total`
    /// when empty or all-zero.
    pub initial: Vec<f64>,
}

/// Summary of an iterative reconstruction run.
#[derive(Debug, Clone)]
pub struct IterativeReport {
    /// Reconstructed image, `n x n` row-major.
    pub image: Vec<f64>,
    /// Iterations actually performed.
    pub iterations: usize,
    /// Total activity of the reconstruction.
    pub total_activity: f64,
    /// Total activity of the initial estimate.
    pub initial_total: f64,
}

/// Run MLEM or OSEM reconstruction. Returns an error for invalid shapes,
/// NaN/negative data, or degenerate subset counts; never panics.
pub fn iterative_reconstruct(req: &IterativeRequest) -> Result<IterativeReport, String> {
    let n = req.n;
    if n == 0 {
        return Err("n must be > 0".into());
    }
    if req.iterations == 0 {
        return Err("iterations must be > 0".into());
    }
    if req.geom.n_angles == 0 || req.geom.n_det == 0 {
        return Err("geometry must have at least one angle and one detector bin".into());
    }
    if req.geom.angles.len() != req.geom.n_angles || req.geom.angles.iter().any(|a| !a.is_finite())
    {
        return Err("geometry angles are inconsistent or contain NaN".into());
    }
    let n_rays = req.geom.n_angles * req.geom.n_det;
    if req.data.len() != n_rays {
        return Err(format!("data length {} != {} rays", req.data.len(), n_rays));
    }
    if req.data.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err("data must be finite and non-negative".into());
    }
    let n_pix = n * n;
    let a = crate::geometry::system_matrix_sparse(&req.geom, n)?;

    // subset row ranges over rays
    let n_subsets = if req.method == IterativeMethod::Osem {
        if req.n_subsets == 0 {
            1
        } else {
            req.n_subsets
        }
    } else {
        1
    };
    if req.method == IterativeMethod::Osem && !n_rays.is_multiple_of(n_subsets) {
        return Err("n_subsets must evenly divide the ray count".into());
    }

    // sensitivity: column sums of A
    let mut sens = vec![0.0f64; n_pix];
    for r in 0..n_rays {
        let (cols, vals) = a.row(r);
        for (&k, &v) in cols.iter().zip(vals.iter()) {
            sens[k] += v;
        }
    }

    // initial estimate
    let mut x = req.initial.clone();
    if x.len() != n_pix || x.iter().all(|v| *v == 0.0) {
        let data_total: f64 = req.data.iter().sum();
        let sens_total: f64 = sens.iter().sum();
        let uniform = if sens_total > 0.0 {
            data_total / sens_total
        } else {
            0.0
        };
        x = vec![uniform.max(1e-12); n_pix];
    }
    if x.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err("initial estimate must be finite and non-negative".into());
    }
    let initial_total: f64 = x.iter().sum();

    let rays_per_subset = n_rays / n_subsets;
    // Precompute subset sensitivities once outside the iteration loop.
    let subset_sens: Vec<Vec<f64>> = if req.method == IterativeMethod::Osem {
        (0..n_subsets)
            .map(|s| {
                subset_sensitivity_sparse(&a, n_pix, s * rays_per_subset, (s + 1) * rays_per_subset)
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut ratio = vec![0.0f64; rays_per_subset];
    let mut num = vec![0.0f64; n_pix];
    for _ in 0..req.iterations {
        if req.method == IterativeMethod::Osem {
            for (s, sens_s) in subset_sens.iter().enumerate() {
                mlem_update_sparse(
                    &a,
                    &req.data,
                    &mut x,
                    sens_s,
                    s * rays_per_subset,
                    (s + 1) * rays_per_subset,
                    &mut ratio,
                    &mut num,
                );
            }
        } else {
            mlem_update_sparse(
                &a, &req.data, &mut x, &sens, 0, n_rays, &mut ratio, &mut num,
            );
        }
    }

    let total_activity: f64 = x.iter().sum();
    Ok(IterativeReport {
        image: x,
        iterations: req.iterations,
        total_activity,
        initial_total,
    })
}

/// Column sums of sparse `A` restricted to rays `[r0, r1)`.
fn subset_sensitivity_sparse(
    a: &crate::geometry::SparseSystemMatrix,
    n_pix: usize,
    r0: usize,
    r1: usize,
) -> Vec<f64> {
    let mut sens = vec![0.0f64; n_pix];
    for r in r0..r1 {
        let (cols, vals) = a.row(r);
        for (&k, &v) in cols.iter().zip(vals.iter()) {
            sens[k] += v;
        }
    }
    sens
}

/// One sparse MLEM partial update over rays `[r0, r1)`:
/// `x_j <- x_j / sens_j * sum_i A_ij * y_i / (A x)_i`.
#[allow(clippy::too_many_arguments)]
fn mlem_update_sparse(
    a: &crate::geometry::SparseSystemMatrix,
    y: &[f64],
    x: &mut [f64],
    sens: &[f64],
    r0: usize,
    r1: usize,
    ratio: &mut [f64],
    num: &mut [f64],
) {
    // forward projection over the subset rows
    for (idx, r) in (r0..r1).enumerate() {
        let (cols, vals) = a.row(r);
        let mut ax = 0.0f64;
        for (&k, &v) in cols.iter().zip(vals.iter()) {
            ax += v * x[k];
        }
        ratio[idx] = if ax > 0.0 { y[r] / ax } else { 0.0 };
    }
    // backprojection of the ratio, weighted by sensitivity
    num.fill(0.0);
    for (idx, r) in (r0..r1).enumerate() {
        let rr = ratio[idx];
        if rr == 0.0 {
            continue;
        }
        let (cols, vals) = a.row(r);
        for (&k, &v) in cols.iter().zip(vals.iter()) {
            num[k] += v * rr;
        }
    }
    for j in 0..x.len() {
        if sens[j] > 0.0 {
            x[j] *= num[j] / sens[j];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::ParallelBeamGeometry;

    fn req(
        n: usize,
        n_angles: usize,
        n_det: usize,
        method: IterativeMethod,
        iters: usize,
        subsets: usize,
    ) -> IterativeRequest {
        let geom = ParallelBeamGeometry::uniform(n_angles, n_det).unwrap();
        let n_rays = n_angles * n_det;
        IterativeRequest {
            n,
            geom,
            data: vec![1.0; n_rays],
            method,
            iterations: iters,
            n_subsets: subsets,
            initial: Vec::new(),
        }
    }

    #[test]
    fn validation_rejects_bad_requests() {
        assert!(iterative_reconstruct(&req(0, 4, 4, IterativeMethod::Mlem, 1, 1)).is_err());
        assert!(iterative_reconstruct(&req(8, 4, 4, IterativeMethod::Mlem, 0, 1)).is_err());
        let mut r = req(8, 4, 4, IterativeMethod::Mlem, 1, 1);
        r.data.push(0.0);
        assert!(iterative_reconstruct(&r).is_err());
        let mut r = req(8, 4, 4, IterativeMethod::Mlem, 1, 1);
        r.data[0] = -1.0;
        assert!(iterative_reconstruct(&r).is_err());
        let r = req(8, 4, 4, IterativeMethod::Osem, 1, 3);
        assert!(iterative_reconstruct(&r).is_err()); // 16 rays % 3 != 0
    }

    #[test]
    fn mlem_and_osem_converge_to_finite_nonnegative_images() {
        for method in [IterativeMethod::Mlem, IterativeMethod::Osem] {
            let rep = iterative_reconstruct(&req(
                8,
                8,
                8,
                method,
                20,
                if method == IterativeMethod::Osem {
                    4
                } else {
                    1
                },
            ))
            .unwrap();
            assert_eq!(rep.image.len(), 64);
            assert!(rep.image.iter().all(|v| v.is_finite() && *v >= 0.0));
        }
    }
}
