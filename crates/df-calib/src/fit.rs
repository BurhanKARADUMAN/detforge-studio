//! Small Levenberg–Marquardt least-squares fitter (numerical Jacobian, covariance from JᵀWJ).

/// Result of a weighted least-squares fit.
#[derive(Debug, Clone, PartialEq)]
pub struct FitResult {
    pub params: Vec<f64>,
    /// 1σ uncertainties scaled by sqrt(χ²/ndf) when ndf > 0.
    pub errors: Vec<f64>,
    pub chi2: f64,
    pub ndf: usize,
    pub converged: bool,
}

/// Solves A x = b in-place for a small dense row-major n×n system (Gauss–Jordan with pivoting),
/// writing the solution into `out`.
fn solve_flat(a: &mut [f64], b: &mut [f64], n: usize, out: &mut [f64]) -> bool {
    if a.len() < n * n || b.len() < n || out.len() < n {
        return false;
    }
    if !a[..n * n].iter().copied().all(f64::is_finite) {
        return false;
    }
    if !b[..n].iter().copied().all(f64::is_finite) {
        return false;
    }
    for c in 0..n {
        let Some(p) = (c..n).max_by(|&i, &j| a[i * n + c].abs().total_cmp(&a[j * n + c].abs()))
        else {
            return false;
        };
        let piv_abs = a[p * n + c].abs();
        if !piv_abs.is_finite() || piv_abs < 1e-300 {
            return false;
        }
        if p != c {
            let c_row = c * n;
            let p_row = p * n;
            for k in 0..n {
                a.swap(c_row + k, p_row + k);
            }
            b.swap(c, p);
        }
        let piv = a[c * n + c];
        for r in 0..n {
            if r != c {
                let r_row = r * n;
                let c_row = c * n;
                let f = a[r_row + c] / piv;
                if !f.is_finite() {
                    return false;
                }
                for k in c..n {
                    let updated = a[r_row + k] - f * a[c_row + k];
                    if !updated.is_finite() {
                        return false;
                    }
                    a[r_row + k] = updated;
                }
                let updated_b = b[r] - f * b[c];
                if !updated_b.is_finite() {
                    return false;
                }
                b[r] = updated_b;
            }
        }
    }
    for (i, (slot, &bi)) in out[..n].iter_mut().zip(b[..n].iter()).enumerate() {
        let val = bi / a[i * n + i];
        if !val.is_finite() {
            return false;
        }
        *slot = val;
    }
    true
}

fn invert_flat(a: &[f64], n: usize) -> Option<Vec<f64>> {
    if a.len() != n * n {
        return None;
    }
    let mut inv = vec![0.0; n * n];
    let mut work_a = vec![0.0; n * n];
    let mut work_b = vec![0.0; n];
    let mut col = vec![0.0; n];
    for j in 0..n {
        work_a.copy_from_slice(a);
        work_b.fill(0.0);
        work_b[j] = 1.0;
        if !solve_flat(&mut work_a, &mut work_b, n, &mut col) {
            return None;
        }
        for (i, &v) in col.iter().enumerate() {
            inv[i * n + j] = v;
        }
    }
    Some(inv)
}

pub(crate) fn invert(a: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = a.len();
    if a.iter().any(|row| row.len() != n) {
        return None;
    }
    let mut flat = Vec::with_capacity(n * n);
    for row in a {
        flat.extend_from_slice(row);
    }
    let inv = invert_flat(&flat, n)?;
    Some((0..n).map(|i| inv[i * n..(i + 1) * n].to_vec()).collect())
}

fn cov_diag_error(diag: f64, scale: f64) -> f64 {
    if diag.is_finite() && scale.is_finite() {
        diag.max(0.0).sqrt() * scale
    } else {
        f64::NAN
    }
}

fn fill_jacobian(
    model: &dyn Fn(f64, &[f64]) -> f64,
    x: &[f64],
    sigma: &[f64],
    idx: &[usize],
    p: &[f64],
    p_work: &mut [f64],
    j_flat: &mut [f64],
) {
    let np = p.len();
    p_work.copy_from_slice(p);
    for (row_i, &i) in idx.iter().enumerate() {
        let xi = x[i];
        let sig = sigma[i];
        let base = row_i * np;
        for (k, &orig) in p.iter().enumerate() {
            let h = 1e-6 * orig.abs().max(1e-9);
            p_work[k] = orig + h;
            let f_plus = model(xi, p_work);
            p_work[k] = orig - h;
            let f_minus = model(xi, p_work);
            p_work[k] = orig;
            j_flat[base + k] = (f_plus - f_minus) / (2.0 * h) / sig;
        }
    }
}

fn fill_normal(j_flat: &[f64], m: usize, np: usize, jtj: &mut [f64]) {
    for a in 0..np {
        for b in a..np {
            let mut s = 0.0;
            for r in 0..m {
                let row = r * np;
                s += j_flat[row + a] * j_flat[row + b];
            }
            jtj[a * np + b] = s;
            jtj[b * np + a] = s;
        }
    }
}

/// Fits `model(x, p)` to (x, y) with per-point σ (σ ≤ 0 points are skipped).
pub fn levenberg_marquardt(
    model: &dyn Fn(f64, &[f64]) -> f64,
    x: &[f64],
    y: &[f64],
    sigma: &[f64],
    p0: &[f64],
    max_iter: usize,
) -> FitResult {
    let idx: Vec<usize> = (0..x.len()).filter(|&i| sigma[i] > 0.0).collect();
    let m = idx.len();
    let np = p0.len();
    let chi2_of = |p: &[f64]| -> f64 {
        idx.iter()
            .map(|&i| ((y[i] - model(x[i], p)) / sigma[i]).powi(2))
            .sum()
    };
    let mut p = p0.to_vec();
    let mut chi2 = chi2_of(&p);
    let mut lambda = 1e-3;
    let mut converged = false;

    // Reusable scratch buffers eliminate per-point/per-iteration Vec allocations
    // while keeping IEEE-754 evaluation order bit-identical.
    let mut p_work = vec![0.0; np];
    let mut j_flat = vec![0.0; m * np];
    let mut jtj = vec![0.0; np * np];
    let mut residuals = vec![0.0; m];
    let mut g = vec![0.0; np];
    let mut a_buf = vec![0.0; np * np];
    let mut b_buf = vec![0.0; np];
    let mut dp = vec![0.0; np];
    let mut trial = vec![0.0; np];

    for _ in 0..max_iter {
        fill_jacobian(model, x, sigma, &idx, &p, &mut p_work, &mut j_flat);
        fill_normal(&j_flat, m, np, &mut jtj);
        for (res, &i) in residuals.iter_mut().zip(&idx) {
            *res = y[i] - model(x[i], &p);
        }
        for (a, ga) in g.iter_mut().enumerate() {
            let mut s = 0.0;
            for (row_i, (&i, &res)) in idx.iter().zip(&residuals).enumerate() {
                s += j_flat[row_i * np + a] * res / sigma[i];
            }
            *ga = s;
        }
        let mut improved = false;
        for _ in 0..20 {
            a_buf.copy_from_slice(&jtj);
            for k in 0..np {
                a_buf[k * np + k] *= 1.0 + lambda;
            }
            b_buf.copy_from_slice(&g);
            if !solve_flat(&mut a_buf, &mut b_buf, np, &mut dp) {
                lambda *= 10.0;
                continue;
            }
            for ((t, &pk), &dk) in trial.iter_mut().zip(&p).zip(&dp) {
                *t = pk + dk;
            }
            let c = chi2_of(&trial);
            if c.is_finite() && c <= chi2 {
                let rel = (chi2 - c) / chi2.max(1e-300);
                p.copy_from_slice(&trial);
                chi2 = c;
                lambda = (lambda / 10.0).max(1e-12);
                improved = true;
                if rel < 1e-10 {
                    converged = true;
                }
                break;
            }
            lambda *= 10.0;
        }
        if !improved || converged {
            converged = true;
            break;
        }
    }
    let ndf = m.saturating_sub(np);
    fill_jacobian(model, x, sigma, &idx, &p, &mut p_work, &mut j_flat);
    fill_normal(&j_flat, m, np, &mut jtj);
    let cov = invert_flat(&jtj, np);
    let scale = if ndf > 0 {
        (chi2 / ndf as f64).sqrt()
    } else {
        1.0
    };
    let errors = match cov {
        Some(c) => (0..np)
            .map(|k| cov_diag_error(c[k * np + k], scale))
            .collect(),
        None => vec![f64::NAN; np],
    };
    FitResult {
        params: p,
        errors,
        chi2,
        ndf,
        converged,
    }
}

/// Gaussian peak on a linear background: p = [A, μ, σ, b0, b1].
pub fn gauss_lin(x: f64, p: &[f64]) -> f64 {
    p[0] * (-0.5 * ((x - p[1]) / p[2]).powi(2)).exp() + p[3] + p[4] * (x - p[1])
}

/// Photopeak fit on a histogram (bin centers `x`, counts `y`) inside [lo, hi], Poisson errors.
pub fn fit_peak(x: &[f64], y: &[f64], lo: f64, hi: f64) -> Option<FitResult> {
    let sel: Vec<usize> = (0..x.len()).filter(|&i| x[i] >= lo && x[i] <= hi).collect();
    if sel.len() < 6 {
        return None;
    }
    let xs: Vec<f64> = sel.iter().map(|&i| x[i]).collect();
    let ys: Vec<f64> = sel.iter().map(|&i| y[i]).collect();
    let sig: Vec<f64> = ys.iter().map(|&v| v.max(1.0).sqrt()).collect();
    let (imax, &ymax) = ys.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1))?;
    let edge = 0.5 * (ys[0] + ys[ys.len() - 1]);
    let p0 = [ymax - edge, xs[imax], (hi - lo) / 8.0, edge, 0.0];
    let r = levenberg_marquardt(&gauss_lin, &xs, &ys, &sig, &p0, 200);
    (r.params[2].is_finite() && r.params[0] > 0.0).then(|| {
        let mut r = r;
        r.params[2] = r.params[2].abs();
        r
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_linear_and_gaussian_parameters() {
        let x: Vec<f64> = (0..50).map(|i| i as f64).collect();
        let y: Vec<f64> = x.iter().map(|&v| 3.0 + 0.5 * v).collect();
        let lin = |x: f64, p: &[f64]| p[0] + p[1] * x;
        let r = levenberg_marquardt(&lin, &x, &y, &vec![1.0; 50], &[0.0, 0.0], 100);
        assert!((r.params[0] - 3.0).abs() < 1e-6 && (r.params[1] - 0.5).abs() < 1e-8);

        let p_true = [1000.0, 300.0, 12.0, 20.0, -0.05];
        let xs: Vec<f64> = (0..200).map(|i| 200.0 + i as f64).collect();
        let ys: Vec<f64> = xs.iter().map(|&v| gauss_lin(v, &p_true)).collect();
        let r = fit_peak(&xs, &ys, 240.0, 360.0).unwrap();
        for (a, b) in r.params.iter().zip(p_true) {
            assert!((a - b).abs() < 1e-4 * b.abs().max(1.0), "{:?}", r.params);
        }
    }

    #[test]
    fn uncertainty_matches_poisson_expectation() {
        // σ(μ) of a Gaussian peak with N counts ≈ σ/√N; check within 30 % on a deterministic
        // "noisy" spectrum (alternating ±√y perturbation keeps χ²/ndf ≈ 1).
        let p_true = [400.0, 100.0, 5.0, 0.0, 0.0];
        let xs: Vec<f64> = (0..200).map(|i| i as f64 * 0.5 + 50.0).collect();
        let ys: Vec<f64> = xs
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let m = gauss_lin(v, &p_true) + 1.0;
                m + if i % 2 == 0 { m.sqrt() } else { -m.sqrt() }
            })
            .collect();
        let r = fit_peak(&xs, &ys, 70.0, 130.0).unwrap();
        let n = 400.0 * 5.0 * (2.0 * std::f64::consts::PI).sqrt() / 0.5;
        let expect = 5.0 / n.sqrt();
        assert!(
            (r.errors[1] / expect - 1.0).abs() < 0.3,
            "{} vs {expect}",
            r.errors[1]
        );
    }

    #[test]
    fn flat_lm_matches_reference_vec_lm_bit_for_bit() {
        fn solve_ref(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
            let n = b.len();
            for c in 0..n {
                let p = (c..n).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
                if a[p][c].abs() < 1e-300 {
                    return None;
                }
                a.swap(c, p);
                b.swap(c, p);
                for r in 0..n {
                    if r != c {
                        let f = a[r][c] / a[c][c];
                        for k in c..n {
                            a[r][k] -= f * a[c][k];
                        }
                        b[r] -= f * b[c];
                    }
                }
            }
            Some((0..n).map(|i| b[i] / a[i][i]).collect())
        }
        fn invert_ref(a: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
            let n = a.len();
            let mut cols = Vec::with_capacity(n);
            for j in 0..n {
                let e: Vec<f64> = (0..n).map(|i| f64::from(u8::from(i == j))).collect();
                cols.push(solve_ref(a.to_vec(), e)?);
            }
            Some(
                (0..n)
                    .map(|i| (0..n).map(|j| cols[j][i]).collect())
                    .collect(),
            )
        }
        fn lm_ref(
            model: &dyn Fn(f64, &[f64]) -> f64,
            x: &[f64],
            y: &[f64],
            sigma: &[f64],
            p0: &[f64],
            max_iter: usize,
        ) -> FitResult {
            let idx: Vec<usize> = (0..x.len()).filter(|&i| sigma[i] > 0.0).collect();
            let np = p0.len();
            let chi2_of = |p: &[f64]| -> f64 {
                idx.iter()
                    .map(|&i| ((y[i] - model(x[i], p)) / sigma[i]).powi(2))
                    .sum()
            };
            let mut p = p0.to_vec();
            let mut chi2 = chi2_of(&p);
            let mut lambda = 1e-3;
            let mut converged = false;
            let jac = |p: &[f64]| -> Vec<Vec<f64>> {
                idx.iter()
                    .map(|&i| {
                        (0..np)
                            .map(|k| {
                                let h = 1e-6 * p[k].abs().max(1e-9);
                                let mut a = p.to_vec();
                                let mut b = p.to_vec();
                                a[k] += h;
                                b[k] -= h;
                                (model(x[i], &a) - model(x[i], &b)) / (2.0 * h) / sigma[i]
                            })
                            .collect()
                    })
                    .collect()
            };
            let normal = |j: &[Vec<f64>]| -> Vec<Vec<f64>> {
                (0..np)
                    .map(|a| {
                        (0..np)
                            .map(|b| j.iter().map(|r| r[a] * r[b]).sum())
                            .collect()
                    })
                    .collect()
            };
            for _ in 0..max_iter {
                let j = jac(&p);
                let jtj = normal(&j);
                let g: Vec<f64> = (0..np)
                    .map(|a| {
                        idx.iter()
                            .zip(&j)
                            .map(|(&i, r)| r[a] * (y[i] - model(x[i], &p)) / sigma[i])
                            .sum()
                    })
                    .collect();
                let mut improved = false;
                for _ in 0..20 {
                    let mut a = jtj.clone();
                    for (k, row) in a.iter_mut().enumerate() {
                        row[k] *= 1.0 + lambda;
                    }
                    let Some(dp) = solve_ref(a, g.clone()) else {
                        lambda *= 10.0;
                        continue;
                    };
                    let trial: Vec<f64> = p.iter().zip(&dp).map(|(a, b)| a + b).collect();
                    let c = chi2_of(&trial);
                    if c.is_finite() && c <= chi2 {
                        let rel = (chi2 - c) / chi2.max(1e-300);
                        p = trial;
                        chi2 = c;
                        lambda = (lambda / 10.0).max(1e-12);
                        improved = true;
                        if rel < 1e-10 {
                            converged = true;
                        }
                        break;
                    }
                    lambda *= 10.0;
                }
                if !improved || converged {
                    converged = true;
                    break;
                }
            }
            let ndf = idx.len().saturating_sub(np);
            let cov = invert_ref(&normal(&jac(&p)));
            let scale = if ndf > 0 {
                (chi2 / ndf as f64).sqrt()
            } else {
                1.0
            };
            let errors = match cov {
                Some(c) => (0..np).map(|k| c[k][k].max(0.0).sqrt() * scale).collect(),
                None => vec![f64::NAN; np],
            };
            FitResult {
                params: p,
                errors,
                chi2,
                ndf,
                converged,
            }
        }

        let p_true = [850.0, 312.5, 14.2, 27.0, -0.04];
        let xs: Vec<f64> = (0..120).map(|i| 240.0 + i as f64 * 1.25).collect();
        let ys: Vec<f64> = xs
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let m = gauss_lin(v, &p_true);
                m + if i.is_multiple_of(3) { 4.5 } else { -2.25 }
            })
            .collect();
        let sig: Vec<f64> = ys.iter().map(|&v| v.max(1.0).sqrt()).collect();
        let p0 = [800.0, 310.0, 18.0, 25.0, 0.0];

        let got = levenberg_marquardt(&gauss_lin, &xs, &ys, &sig, &p0, 200);
        let expected = lm_ref(&gauss_lin, &xs, &ys, &sig, &p0, 200);

        assert_eq!(got.ndf, expected.ndf);
        assert_eq!(got.converged, expected.converged);
        assert_eq!(got.chi2.to_bits(), expected.chi2.to_bits());
        assert_eq!(got.params.len(), expected.params.len());
        for (a, b) in got.params.iter().zip(&expected.params) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
        for (a, b) in got.errors.iter().zip(&expected.errors) {
            assert_eq!(a.to_bits(), b.to_bits());
        }
    }

    #[test]
    fn solve_and_invert_reject_nan_inf_singular_and_overflow() {
        let mut out = [0.0; 2];

        // NaN in matrix column must be rejected rather than picked as pivot by total_cmp.
        let mut a_nan = [1.0, 0.0, f64::NAN, 1.0];
        let mut b = [1.0, 2.0];
        assert!(!solve_flat(&mut a_nan, &mut b, 2, &mut out));
        assert!(invert_flat(&[1.0, 0.0, f64::NAN, 1.0], 2).is_none());
        assert!(invert(&[vec![1.0, 0.0], vec![f64::NAN, 1.0]]).is_none());

        // +Inf and -Inf entries must be rejected.
        for bad in [f64::INFINITY, f64::NEG_INFINITY] {
            let mut a_inf = [bad, 0.0, 0.0, 1.0];
            let mut b_inf = [1.0, 1.0];
            assert!(!solve_flat(&mut a_inf, &mut b_inf, 2, &mut out));
            assert!(invert_flat(&[bad, 0.0, 0.0, 1.0], 2).is_none());
            assert!(invert(&[vec![bad, 0.0], vec![0.0, 1.0]]).is_none());
        }

        // Non-finite RHS must be rejected even with an identity matrix.
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut a_id = [1.0, 0.0, 0.0, 1.0];
            let mut b_bad = [bad, 1.0];
            assert!(!solve_flat(&mut a_id, &mut b_bad, 2, &mut out));
        }

        // Singular matrix and overflow during back-division must be rejected.
        let mut a_sing = [1.0, 2.0, 2.0, 4.0];
        let mut b_sing = [1.0, 2.0];
        assert!(!solve_flat(&mut a_sing, &mut b_sing, 2, &mut out));
        assert!(invert_flat(&[1.0, 2.0, 2.0, 4.0], 2).is_none());

        let mut a_tiny = [1e-250, 0.0, 0.0, 1e-250];
        let mut b_huge = [1e200, 1.0];
        assert!(!solve_flat(&mut a_tiny, &mut b_huge, 2, &mut out));

        // Ragged matrix passed to invert must return None rather than panicking.
        assert!(invert(&[vec![1.0, 0.0], vec![1.0]]).is_none());
    }

    #[test]
    fn non_finite_covariance_never_reports_zero_uncertainty() {
        assert!(cov_diag_error(f64::NAN, 1.0).is_nan());
        assert!(cov_diag_error(f64::INFINITY, 1.0).is_nan());
        assert!(cov_diag_error(f64::NEG_INFINITY, 1.0).is_nan());
        assert!(cov_diag_error(1.0, f64::NAN).is_nan());
        assert!(cov_diag_error(1.0, f64::INFINITY).is_nan());
        assert!((cov_diag_error(4.0, 1.5) - 3.0).abs() < 1e-12);

        let x: Vec<f64> = (0..10).map(|i| i as f64).collect();
        let y: Vec<f64> = x.iter().map(|&v| 2.0 + v).collect();
        let sigma = vec![1.0; 10];

        // Model is finite at p0 (so chi2 and scale are finite with ndf > 0) but yields NaN
        // on Jacobian perturbations; errors must be NaN, never silently 0.0.
        let nan_jac = |xv: f64, p: &[f64]| {
            if (p[0] - 1.0).abs() < 1e-12 && (p[1] - 1.0).abs() < 1e-12 {
                p[0] + p[1] * xv
            } else {
                f64::NAN
            }
        };
        let r_nan = levenberg_marquardt(&nan_jac, &x, &y, &sigma, &[1.0, 1.0], 10);
        assert!(r_nan.chi2.is_finite());
        assert_eq!(r_nan.ndf, 8);
        assert!(r_nan.errors.iter().copied().all(f64::is_nan));

        // Same with +Inf Jacobian entries (one-sided Inf so f_plus - f_minus = +Inf).
        let inf_jac = |xv: f64, p: &[f64]| {
            if p[0] > 1.0 {
                f64::INFINITY
            } else {
                p[0] + p[1] * xv
            }
        };
        let r_inf = levenberg_marquardt(&inf_jac, &x, &y, &sigma, &[1.0, 1.0], 10);
        assert!(r_inf.chi2.is_finite());
        assert_eq!(r_inf.ndf, 8);
        assert!(r_inf.errors.iter().copied().all(f64::is_nan));
    }

    #[test]
    fn invert_rejects_non_square_and_ragged_matrices() {
        assert!(invert(&[vec![1.0, 0.0], vec![1.0]]).is_none());
        assert!(invert(&[vec![1.0, 0.0], vec![0.0, 1.0, 2.0]]).is_none());
        assert!(invert(&[vec![1.0], vec![0.0, 1.0]]).is_none());
        assert!(invert(&[vec![1.0, 0.0, 0.0], vec![0.0, 1.0, 0.0]]).is_none());
        assert!(invert(&[Vec::new()]).is_none());
        assert_eq!(invert(&[]), Some(Vec::new()));

        let inv = invert(&[vec![2.0, 0.0], vec![0.0, 4.0]]).unwrap();
        assert!((inv[0][0] - 0.5).abs() < 1e-12);
        assert!(inv[0][1].abs() < 1e-12);
        assert!(inv[1][0].abs() < 1e-12);
        assert!((inv[1][1] - 0.25).abs() < 1e-12);
    }
}
