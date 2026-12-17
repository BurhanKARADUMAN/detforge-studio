//! Genel Levenberg-Marquardt en küçük kareler fit'i (sayısal Jacobian) ve
//! normal matris tensinden kovaryans/belirsizlik çıkarımı.

/// Fit sonucu: parametreler, kovaryans, 1σ belirsizlikler, chi², yakınsama.
#[derive(Debug, Clone)]
pub struct FitOutcome {
    pub params: Vec<f64>,
    /// Kovaryans matrisi (satır = parametre). Singular ise boş.
    pub covariance: Vec<Vec<f64>>,
    /// 1σ belirsizlikler; Kovaryans singular ise `f64::NAN`.
    pub errors: Vec<f64>,
    pub chi2: f64,
    /// Serbestlik derecesi (n_obs - n_params).
    pub ndf: i64,
    pub converged: bool,
    pub iterations: usize,
}

impl FitOutcome {
    /// `errors[i]` NaN değilse pozitifse parametre 1σ belirsizliğini döndürür.
    pub fn error(&self, i: usize) -> f64 {
        self.errors.get(i).copied().unwrap_or(f64::NAN)
    }
}

/// Gauss-Jordan kısmi pivotlamalı ters matris. Singular ise `None`.
pub fn invert_matrix(m: Vec<Vec<f64>>) -> Option<Vec<Vec<f64>>> {
    let n = m.len();
    if n == 0 {
        return Some(vec![]);
    }
    let mut a: Vec<Vec<f64>> = Vec::with_capacity(n);
    for (i, row) in m.iter().enumerate() {
        if row.len() != n {
            return None;
        }
        let mut r = Vec::with_capacity(2 * n);
        r.extend_from_slice(row);
        for j in 0..n {
            r.push(if i == j { 1.0 } else { 0.0 });
        }
        a.push(r);
    }
    for col in 0..n {
        // Kısmi pivot: kolondaki en büyük mutlak değeri seç.
        let mut pivot = col;
        for r in col + 1..n {
            if a[r][col].abs() > a[pivot][col].abs() {
                pivot = r;
            }
        }
        if a[pivot][col].abs() < 1e-14 {
            return None;
        }
        a.swap(col, pivot);
        let d = a[col][col];
        for v in a[col].iter_mut().take(2 * n) {
            *v /= d;
        }
        for r in 0..n {
            if r == col {
                continue;
            }
            let f = a[r][col];
            if f != 0.0 {
                for j in 0..2 * n {
                    a[r][j] -= f * a[col][j];
                }
            }
        }
    }
    Some(a.into_iter().map(|row| row[n..].to_vec()).collect())
}

/// `model(x_i, p)` ile tanımlı, ağırlıklı (1/σ_i) en küçük kareler LM fit'i.
///
/// `sigma[i]` tüm noktalar için > 0 olmalı (Poisson için `sqrt(max(y,1))`).
/// Adım boyutu merkezî farkla sayısal hesaplanır; Jacobian'ın köşegeni
/// Marquardt ölçeklemesi (λ·diag(JᵀJ)) ile düzenlenir.
pub fn fit_model(
    model: impl Fn(f64, &[f64]) -> f64,
    x: &[f64],
    y: &[f64],
    sigma: &[f64],
    p0: &[f64],
    max_iter: usize,
) -> FitOutcome {
    assert_eq!(x.len(), y.len(), "x ve y uzunlukları eşit olmalı");
    assert_eq!(x.len(), sigma.len(), "x ve sigma uzunlukları eşit olmalı");
    let np = p0.len();
    assert!(np > 0, "en az bir parametre gerekli");
    assert!(
        x.len() >= np,
        "gözlem sayısı parametre sayısından az olamaz"
    );

    let chi2_of = |p: &[f64]| -> f64 {
        x.iter()
            .zip(y.iter())
            .zip(sigma.iter())
            .map(|((&xi, &yi), &si)| ((yi - model(xi, p)) / si).powi(2))
            .sum()
    };

    let mut p = p0.to_vec();
    let mut chi2 = chi2_of(&p);
    let mut lambda = 1e-3f64;
    let mut converged = false;
    let mut iterations = 0usize;
    let mut last_jtj: Vec<Vec<f64>> = vec![vec![0.0; np]; np];
    let mut stall = 0usize;
    const STALL_MAX: usize = 8;

    for _ in 0..max_iter {
        iterations += 1;
        // Sayısal Jacobian: J[i][k] = d model(x_i, p) / d p_k / sigma_i
        let mut jac = vec![vec![0.0; np]; x.len()];
        for k in 0..np {
            let h = 1e-5 * p[k].abs().max(1.0);
            for (i, &xi) in x.iter().enumerate() {
                let mut pp = p.clone();
                pp[k] += h;
                let fp = model(xi, &pp);
                let mut pm = p.clone();
                pm[k] -= h;
                let fm = model(xi, &pm);
                jac[i][k] = (fp - fm) / (2.0 * h) / sigma[i];
            }
        }
        // JᵀJ ve Jᵀr
        let mut jtj = vec![vec![0.0; np]; np];
        let mut jtr = vec![0.0; np];
        for i in 0..x.len() {
            let r = (y[i] - model(x[i], &p)) / sigma[i];
            for k in 0..np {
                jtr[k] += jac[i][k] * r;
                for l in 0..np {
                    jtj[k][l] += jac[i][k] * jac[i][l];
                }
            }
        }
        last_jtj = jtj.clone();

        // Ölçeklendirilmiş Marquardt: amp~1e4, center~1e3, σ~1 ölçek farkı.
        // δ_k = argmin ||Jδ - r||, |δ_k| ≤ λ·|p_k|·max(1,|p_k|) kısıtını
        // adım sonrası uygula (trust region). diag(JᵀJ) ölçeklemesi tek başına
        // yetmez: amp adımı σ'yı negative çekip çukuru bozuyordu.
        let mut a = jtj.clone();
        for (k, row) in a.iter_mut().enumerate().take(np) {
            let d = row[k].max(1e-12);
            row[k] += lambda * d;
        }
        let mut delta = match invert_matrix(a) {
            Some(inv) => {
                let mut d = vec![0.0; np];
                for k in 0..np {
                    let mut s = 0.0;
                    for l in 0..np {
                        s += inv[k][l] * jtr[l];
                    }
                    d[k] = s;
                }
                d
            }
            None => {
                // Singular Jacobian: λ'yı büyütüp tekrar dene.
                lambda *= 10.0;
                if lambda > 1e12 {
                    break;
                }
                continue;
            }
        };
        // Not: mutlak trust-region kısıtı (|δ_k| ≤ λ·max(1,|p_k|)) YOK.
        // λ başarıda küçüldüğü için böyle bir mutlak kısıt adımları boğup
        // fit'i erken "converged" ilan ediyordu; Marquardt diyagonal
        // sönümleme (λ·diag(JᵀJ)) adım boyutunu zaten düzenliyor.
        // σ ve τ pozitif kalmalı: negatif σ, modelde abs ile korunur ama
        // fit çukurunu bozar; mutlak değere al.
        for v in delta.iter_mut() {
            if v.is_nan() || v.is_infinite() {
                *v = 0.0;
            }
        }

        let mut pn = p.clone();
        for k in 0..np {
            pn[k] += delta[k];
        }
        let chi2n = chi2_of(&pn);
        if chi2n.is_finite() && chi2n < chi2 {
            let rel = (chi2 - chi2n) / chi2.max(1e-30);
            p = pn;
            chi2 = chi2n;
            lambda = (lambda * 0.1).max(1e-12);
            stall = 0;
            if rel < 1e-10 {
                converged = true;
                break;
            }
        } else {
            lambda *= 10.0;
            stall += 1;
            if lambda > 1e12 {
                // Yakınsama kilitlendi (Marquardt λ şişmesi): başlangıca dön.
                // Deterministik seed ile aynı restart'lar; çukur içinden kaçış
                // için tek parametre pertürbasyonu denenebilir.
                if stall >= STALL_MAX {
                    stall = 0;
                    lambda = 1e-3;
                    p = p0.to_vec();
                    chi2 = chi2_of(&p);
                    // Kilitli pik parametresi σ→0'a çökebiliyor; başlangıç
                    // değerini koru ama fit sırasında parametreyi serbest tut.
                }
            }
        }
    }

    // Kovaryans = (JᵀJ)^-1 (son noktada); singular ise NaN belirsizlikler.
    let mut cov = vec![vec![f64::NAN; np]; np];
    let mut errors = vec![f64::NAN; np];
    if let Some(inv) = invert_matrix(last_jtj) {
        for k in 0..np {
            let d = inv[k][k];
            if d.is_finite() && d > 0.0 {
                errors[k] = d.sqrt();
            }
        }
        cov = inv;
    }

    FitOutcome {
        params: p,
        covariance: cov,
        errors,
        chi2,
        ndf: x.len() as i64 - np as i64,
        converged,
        iterations,
    }
}
