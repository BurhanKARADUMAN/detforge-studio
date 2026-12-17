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

/// Solves A x = b for a small dense symmetric positive system (Gauss–Jordan with pivoting).
fn solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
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

pub(crate) fn invert(a: &[Vec<f64>]) -> Option<Vec<Vec<f64>>> {
    let n = a.len();
    let mut cols = Vec::with_capacity(n);
    for j in 0..n {
        let e: Vec<f64> = (0..n).map(|i| f64::from(u8::from(i == j))).collect();
        cols.push(solve(a.to_vec(), e)?);
    }
    Some(
        (0..n)
            .map(|i| (0..n).map(|j| cols[j][i]).collect())
            .collect(),
    )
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
            let Some(dp) = solve(a, g.clone()) else {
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
    let cov = invert(&normal(&jac(&p)));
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
}
