//! Compressed sparse row matrices and an iterative solver abstraction.
//! Own implementation: preconditioned conjugate gradients with Jacobi or IC(0).

use rayon::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub struct Csr {
    pub n: usize,
    pub row_ptr: Vec<usize>,
    pub col: Vec<usize>,
    pub val: Vec<f64>,
}

/// Triplet accumulator; duplicates are summed by [`Triplets::to_csr`].
#[derive(Debug, Clone, Default)]
pub struct Triplets {
    pub n: usize,
    pub entries: Vec<(usize, usize, f64)>,
}

impl Triplets {
    pub fn new(n: usize) -> Self {
        Triplets {
            n,
            entries: Vec::new(),
        }
    }
    pub fn add(&mut self, i: usize, j: usize, v: f64) {
        self.entries.push((i, j, v));
    }
    pub fn to_csr(mut self) -> Csr {
        self.entries.par_sort_unstable_by_key(|&(i, j, _)| (i, j));
        let mut row_ptr = vec![0usize; self.n + 1];
        let mut col = Vec::with_capacity(self.entries.len() / 4);
        let mut val: Vec<f64> = Vec::with_capacity(self.entries.len() / 4);
        let mut last = (usize::MAX, usize::MAX);
        for (i, j, v) in self.entries {
            if (i, j) == last {
                *val.last_mut().unwrap() += v;
            } else {
                col.push(j);
                val.push(v);
                row_ptr[i + 1] += 1;
                last = (i, j);
            }
        }
        for i in 0..self.n {
            row_ptr[i + 1] += row_ptr[i];
        }
        Csr {
            n: self.n,
            row_ptr,
            col,
            val,
        }
    }
}

impl Csr {
    /// Zero matrix with the sparsity pattern of `dpn` dofs per node coupled through shared
    /// elements (dof index = node · dpn + component). Use with [`Csr::add`] to assemble large
    /// systems without a triplet list.
    pub fn pattern(n_nodes: usize, elements: &[[usize; 4]], dpn: usize) -> Csr {
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n_nodes];
        for e in elements {
            for &a in e {
                adj[a].extend_from_slice(e);
            }
        }
        for a in &mut adj {
            a.sort_unstable();
            a.dedup();
        }
        let n = n_nodes * dpn;
        let mut row_ptr = Vec::with_capacity(n + 1);
        row_ptr.push(0);
        let mut col = Vec::new();
        for nbrs in &adj {
            for _ in 0..dpn {
                for &b in nbrs {
                    for c in 0..dpn {
                        col.push(b * dpn + c);
                    }
                }
                row_ptr.push(col.len());
            }
        }
        let val = vec![0.0; col.len()];
        Csr {
            n,
            row_ptr,
            col,
            val,
        }
    }

    /// Adds `v` to entry (i, j), which must be in the pattern.
    pub fn add(&mut self, i: usize, j: usize, v: f64) {
        let r = &self.col[self.row_ptr[i]..self.row_ptr[i + 1]];
        let k = r
            .binary_search(&j)
            .expect("entry outside the sparsity pattern");
        self.val[self.row_ptr[i] + k] += v;
    }

    pub fn matvec(&self, x: &[f64], y: &mut [f64]) {
        y.par_iter_mut().enumerate().for_each(|(i, yi)| {
            let mut s = 0.0;
            for k in self.row_ptr[i]..self.row_ptr[i + 1] {
                s += self.val[k] * x[self.col[k]];
            }
            *yi = s;
        });
    }

    pub fn diag(&self) -> Vec<f64> {
        (0..self.n)
            .map(|i| {
                (self.row_ptr[i]..self.row_ptr[i + 1])
                    .find(|&k| self.col[k] == i)
                    .map_or(0.0, |k| self.val[k])
            })
            .collect()
    }

    pub fn get(&self, i: usize, j: usize) -> f64 {
        let r = &self.col[self.row_ptr[i]..self.row_ptr[i + 1]];
        r.binary_search(&j)
            .map_or(0.0, |k| self.val[self.row_ptr[i] + k])
    }

    /// Symmetric Dirichlet elimination: x[d] = g[d] for every (d, g) in `fixed`. Rows and
    /// columns of fixed dofs are zeroed (diagonal 1) and the right-hand side corrected.
    pub fn apply_dirichlet(&mut self, rhs: &mut [f64], fixed: &[(usize, f64)]) {
        let mut is_fixed = vec![None; self.n];
        for &(d, g) in fixed {
            is_fixed[d] = Some(g);
        }
        for i in 0..self.n {
            for k in self.row_ptr[i]..self.row_ptr[i + 1] {
                let j = self.col[k];
                match (is_fixed[i], is_fixed[j]) {
                    (Some(_), _) => self.val[k] = if i == j { 1.0 } else { 0.0 },
                    (None, Some(g)) => {
                        rhs[i] -= self.val[k] * g;
                        self.val[k] = 0.0;
                    }
                    _ => {}
                }
            }
        }
        for &(d, g) in fixed {
            rhs[d] = g;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precond {
    Jacobi,
    /// Incomplete Cholesky with zero fill (falls back to Jacobi if a pivot is not positive).
    Ic0,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SolveInfo {
    pub iterations: usize,
    pub rel_residual: f64,
    pub converged: bool,
    pub preconditioner: String,
}

/// Linear solver abstraction (symmetric positive definite systems).
pub trait LinearSolver {
    fn solve(&self, a: &Csr, b: &[f64], x: &mut [f64]) -> SolveInfo;
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pcg {
    pub rel_tol: f64,
    pub max_iter: usize,
    pub precond: Precond,
}

impl Default for Pcg {
    fn default() -> Self {
        Pcg {
            rel_tol: 1e-10,
            max_iter: 20_000,
            precond: Precond::Ic0,
        }
    }
}

/// IC(0) factor L (lower triangle incl. diagonal, CSR layout of A's lower part).
struct Ic0 {
    row_ptr: Vec<usize>,
    col: Vec<usize>,
    val: Vec<f64>,
}

impl Ic0 {
    fn new(a: &Csr) -> Option<Self> {
        let mut row_ptr = vec![0];
        let mut col = Vec::new();
        let mut val = Vec::new();
        for i in 0..a.n {
            for k in a.row_ptr[i]..a.row_ptr[i + 1] {
                if a.col[k] <= i {
                    col.push(a.col[k]);
                    val.push(a.val[k]);
                }
            }
            row_ptr.push(col.len());
        }
        // row-wise IC(0): L[i][j] = (A[i][j] − Σ_k<j L[i][k] L[j][k]) / L[j][j]
        let n = a.n;
        let mut pos = vec![usize::MAX; n];
        for i in 0..n {
            let (s, e) = (row_ptr[i], row_ptr[i + 1]);
            for k in s..e {
                pos[col[k]] = k;
            }
            for k in s..e {
                let j = col[k];
                let (sj, ej) = (row_ptr[j], row_ptr[j + 1]);
                let mut sum = val[k];
                for m in sj..ej {
                    let c = col[m];
                    if c >= j {
                        break;
                    }
                    if pos[c] != usize::MAX && pos[c] < k {
                        sum -= val[pos[c]] * val[m];
                    }
                }
                if j == i {
                    if sum <= 0.0 {
                        return None;
                    }
                    val[k] = sum.sqrt();
                } else {
                    val[k] = sum / val[ej - 1];
                }
            }
            for k in s..e {
                pos[col[k]] = usize::MAX;
            }
        }
        Some(Ic0 { row_ptr, col, val })
    }

    fn apply(&self, r: &[f64], z: &mut [f64]) {
        let n = r.len();
        // forward L y = r
        for i in 0..n {
            let (s, e) = (self.row_ptr[i], self.row_ptr[i + 1]);
            let mut v = r[i];
            for k in s..e - 1 {
                v -= self.val[k] * z[self.col[k]];
            }
            z[i] = v / self.val[e - 1];
        }
        // backward Lᵀ z = y (column sweep)
        for i in (0..n).rev() {
            let (s, e) = (self.row_ptr[i], self.row_ptr[i + 1]);
            z[i] /= self.val[e - 1];
            let zi = z[i];
            for k in s..e - 1 {
                z[self.col[k]] -= self.val[k] * zi;
            }
        }
    }
}

fn dotp(a: &[f64], b: &[f64]) -> f64 {
    a.par_iter().zip(b).map(|(x, y)| x * y).sum()
}

impl LinearSolver for Pcg {
    fn solve(&self, a: &Csr, b: &[f64], x: &mut [f64]) -> SolveInfo {
        let n = a.n;
        let ic = if self.precond == Precond::Ic0 {
            Ic0::new(a)
        } else {
            None
        };
        let inv_d: Vec<f64> = a
            .diag()
            .iter()
            .map(|d| if *d != 0.0 { 1.0 / d } else { 1.0 })
            .collect();
        let pre = |r: &[f64], z: &mut [f64]| match &ic {
            Some(f) => f.apply(r, z),
            None => z
                .par_iter_mut()
                .zip(r)
                .zip(&inv_d)
                .for_each(|((z, r), d)| *z = r * d),
        };
        let name = if ic.is_some() { "ic0" } else { "jacobi" }.to_string();
        let bnorm = dotp(b, b).sqrt().max(1e-300);
        let mut r = vec![0.0; n];
        a.matvec(x, &mut r);
        r.par_iter_mut().zip(b).for_each(|(r, b)| *r = b - *r);
        let mut z = vec![0.0; n];
        pre(&r, &mut z);
        let mut p = z.clone();
        let mut rz = dotp(&r, &z);
        let mut ap = vec![0.0; n];
        let mut res = dotp(&r, &r).sqrt() / bnorm;
        let mut it = 0;
        while res > self.rel_tol && it < self.max_iter {
            a.matvec(&p, &mut ap);
            let alpha = rz / dotp(&p, &ap);
            x.par_iter_mut().zip(&p).for_each(|(x, p)| *x += alpha * p);
            r.par_iter_mut()
                .zip(&ap)
                .for_each(|(r, ap)| *r -= alpha * ap);
            res = dotp(&r, &r).sqrt() / bnorm;
            it += 1;
            if res <= self.rel_tol {
                break;
            }
            pre(&r, &mut z);
            let rz_new = dotp(&r, &z);
            let beta = rz_new / rz;
            rz = rz_new;
            p.par_iter_mut()
                .zip(&z)
                .for_each(|(p, z)| *p = z + beta * *p);
        }
        SolveInfo {
            iterations: it,
            rel_residual: res,
            converged: res <= self.rel_tol,
            preconditioner: name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1D Laplacian (tridiagonal 2, −1) of size n.
    fn lap1d(n: usize) -> Csr {
        let mut t = Triplets::new(n);
        for i in 0..n {
            t.add(i, i, 2.0);
            if i > 0 {
                t.add(i, i - 1, -1.0);
            }
            if i + 1 < n {
                t.add(i, i + 1, -1.0);
            }
        }
        t.to_csr()
    }

    #[test]
    fn csr_assembly_sums_duplicates_and_solvers_agree() {
        let mut t = Triplets::new(2);
        t.add(0, 0, 1.0);
        t.add(0, 0, 2.0);
        t.add(1, 0, -1.0);
        t.add(1, 1, 4.0);
        let a = t.to_csr();
        assert_eq!(a.get(0, 0), 3.0);
        assert_eq!(a.get(0, 1), 0.0);
        let a = lap1d(200);
        let xe: Vec<f64> = (0..200).map(|i| (i as f64 * 0.1).sin()).collect();
        let mut b = vec![0.0; 200];
        a.matvec(&xe, &mut b);
        for pc in [Precond::Jacobi, Precond::Ic0] {
            let mut x = vec![0.0; 200];
            let info = Pcg {
                precond: pc,
                ..Default::default()
            }
            .solve(&a, &b, &mut x);
            assert!(info.converged, "{info:?}");
            let err = x
                .iter()
                .zip(&xe)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f64::max);
            assert!(err < 1e-6, "{pc:?}: {err}");
        }
        // IC(0) of a tridiagonal matrix is exact Cholesky → 1 iteration
        let mut x = vec![0.0; 200];
        let info = Pcg::default().solve(&a, &b, &mut x);
        assert!(info.iterations <= 2, "{info:?}");
    }

    #[test]
    fn dirichlet_elimination_keeps_symmetry() {
        let mut a = lap1d(5);
        let mut b = vec![0.0; 5];
        a.apply_dirichlet(&mut b, &[(0, 1.0), (4, 3.0)]);
        for i in 0..5 {
            for j in 0..5 {
                assert_eq!(a.get(i, j), a.get(j, i));
            }
        }
        let mut x = vec![0.0; 5];
        Pcg::default().solve(&a, &b, &mut x);
        for (i, v) in x.iter().enumerate() {
            assert!((v - (1.0 + 0.5 * i as f64)).abs() < 1e-9, "{x:?}");
        }
    }
}
