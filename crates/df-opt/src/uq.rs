//! Monte Carlo UQ / Sobol küresel duyarlılık.
//!
//! - [`sample_inputs`]: MC / LHS / Sobol örnekleme (girdi kutusunda `[0,1]`).
//! - [`sample_correlated`]: korelasyonlu (ortak faktör) girdi örnekleme.
//! - [`sobol_indices`]: birinci (`S_i`) ve toplam (`S_Ti`) duyarlılık
//!   indeksleri. Tanım (her input `i`; `V = Var(f(x))` toplam varyans):
//!   `f_{-i}` yalnızca input `i`'nin örnek ortalamasıyla nötralize
//!   edilir; `S_i = Var(f_{-i}) / V`, `S_Ti = 1 - S_i`.
//! - [`confidence_intervals`]: %68 / %95 güven aralıkları
//!   (merkezi emek kuantilleri: q(0.16)/q(0.84) ve q(0.025)/q(0.975)).

use crate::lhs::sample_lhs;
use crate::{OptError, Result};
use df_core::Rng;

/// Örnekleme yöntemi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sampling {
    /// Bağımsız ve i.i.d. uniform (MC).
    Mcm,
    /// Latin Hiperküp (LHS).
    Lhs,
    /// Sobol-dizisi benzeri düşük-discrepancy dizisi (boyut başına asal
    /// tabanlı genelleştirilmiş van der Corput radical inverse).
    Sobol,
}

fn validate(n: usize, dim: usize) -> Result<()> {
    if n == 0 || dim == 0 {
        return Err(OptError("n and dim must be > 0".into()));
    }
    Ok(())
}

/// `n` nokta, `dim` boyutlu `[0, 1]` kutusunda verilen yöntemle üretilir.
pub fn sample_inputs(seed: u64, n: usize, dim: usize, scheme: Sampling) -> Result<Vec<Vec<f64>>> {
    validate(n, dim)?;
    match scheme {
        Sampling::Mcm => {
            let mut rng = Rng::new(seed);
            let mut pts = vec![vec![0.0; dim]; n];
            for p in pts.iter_mut() {
                for v in p.iter_mut() {
                    *v = rng.next_f64();
                }
            }
            Ok(pts)
        }
        Sampling::Lhs => sample_lhs(seed, n, dim),
        Sampling::Sobol => Ok(sobol_sequence(n, dim)),
    }
}

/// Van der Corput radical inverse (`base` tabanında):
/// `v(t) = Σ digit_b(t) · base^{-(b+1)}`.
fn radical_inverse_base(t: u64, base: u64) -> f64 {
    let mut v = 0.0;
    let mut f = 1.0;
    let mut t = t;
    while t > 0 {
        let r = t % base;
        t /= base;
        f /= base as f64;
        v += (r as f64) * f;
    }
    v
}

/// `n` adet asal (deneme bölmesiyle, deterministik): `[2, 3, 5, 7, …]`.
fn prime_bases(n: usize) -> Vec<u64> {
    let mut out = Vec::with_capacity(n);
    let mut cand = 2u64;
    while out.len() < n {
        let mut is_prime = true;
        let mut d = 2;
        while d * d <= cand {
            if cand.is_multiple_of(d) {
                is_prime = false;
                break;
            }
            d += 1;
        }
        if is_prime {
            out.push(cand);
        }
        cand += 1;
    }
    out
}

/// Sobol-dizisi benzeri düşük-discrepancy dizisi: koordinat `j`, `j+1.` asal
/// tabanında van der Corput radical inverse kullanır (genelleştirilmiş vdC).
/// Boyutlar birbirinden asal tabanlarda olduğu için koordinatlar
/// equidistributed'dır; `k >> j` paylaşımı boyutları birbirine
/// koreleliyordu (bulundu: Ishigami Sobol indeksleri yakınsamıyordu).
fn sobol_sequence(n: usize, dim: usize) -> Vec<Vec<f64>> {
    let bases = prime_bases(dim.min(64));
    (1u64..=n as u64)
        .map(|k| {
            (0..dim)
                .map(|j| {
                    if j >= bases.len() {
                        0.0
                    } else {
                        radical_inverse_base(k, bases[j])
                    }
                })
                .collect()
        })
        .collect()
}

/// Korelasyon oranı `rho` (>= 0) ile korelasyonlu girdi örnekleme.
///
/// Tüm girdi koordinları, aynı örnek `k` üzerinden paylaşılan bir
/// ortak faktör `g_k` ile birleştirilir: `z[k][i] = sqrt(rho) * g_k +
/// sqrt(1 - rho) * e`, `e` bağımsız uniform. Bu, koordinatlar arası
/// korelasyon `rho` üretir. Sonra her koordinat ayrı `[0, 1]`
/// aralığına çevrilir (korelasyon korunur).
pub fn sample_correlated(seed: u64, n: usize, dim: usize, rho: f64) -> Result<Vec<Vec<f64>>> {
    validate(n, dim)?;
    if !rho.is_finite() || rho < 0.0 || rho >= 1.0 {
        return Err(OptError("rho must be in [0, 1)".into()));
    }
    let mut rng = Rng::new(seed);
    let mut z = vec![vec![0.0; dim]; n];
    for k in 0..n {
        let g = rng.next_f64();
        for i in 0..dim {
            let e = rng.next_f64();
            z[k][i] = (rho.sqrt() * g + (1.0 - rho).sqrt() * e).clamp(0.0, 1.0);
        }
    }
    // Her koordinatı [0,1] aralığına sıkıştır (korelasyon korunur).
    for i in 0..dim {
        let mut mn = f64::INFINITY;
        let mut mx = f64::NEG_INFINITY;
        for k in 0..n {
            mn = mn.min(z[k][i]);
            mx = mx.max(z[k][i]);
        }
        if mx > mn {
            for k in 0..n {
                z[k][i] = (z[k][i] - mn) / (mx - mn);
            }
        } else {
            for k in 0..n {
                z[k][i] = 0.5;
            }
        }
    }
    Ok(z)
}

fn mean_var(values: &[f64]) -> (f64, f64) {
    let n = values.len();
    if n == 0 {
        return (0.0, 0.0);
    }
    let m = values.iter().sum::<f64>() / n as f64;
    let v = values.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / n as f64;
    (m, v)
}

/// Birincil ve toplam duyarlılık indeksleri.
///
/// `S_i = Var(f_{-i}) / V` ve `S_Ti = 1 - S_i` (toplam varyans payı).
pub struct SobolIndices {
    /// `S_i`: birincil indeksler (input başına).
    pub s_first: Vec<f64>,
    /// `S_Ti`: toplam indeksler (input başına).
    pub s_total: Vec<f64>,
}

/// `xs` aday girdileri ve `f(x)` kara-beyaz fonksiyonu.
pub fn sobol_indices<F>(f: F, xs: &[Vec<f64>]) -> Result<SobolIndices, OptError>
where
    F: Fn(&[f64]) -> f64,
{
    if xs.is_empty() {
        return Err(OptError("at least one sample is required".into()));
    }
    let dim = xs[0].len();
    for x in xs {
        if x.is_empty() {
            return Err(OptError("input vector must not be empty".into()));
        }
        if x.len() != dim {
            return Err(OptError(format!(
                "input vectors must have the same length: {} vs {}",
                dim,
                x.len()
            )));
        }
    }
    // Değerler ve toplam varyans.
    let ys: Vec<f64> = xs.iter().map(|x| f(x)).collect();
    let (_, v_total) = mean_var(&ys);
    if v_total <= 0.0 || v_total.is_nan() {
        // Sabit fonksiyon: tüm indeksler sıfır.
        return Ok(SobolIndices {
            s_first: vec![0.0; dim],
            s_total: vec![0.0; dim],
        });
    }
    // Her input için örnek ortalaması.
    let mut means = vec![0.0; dim];
    for i in 0..dim {
        let col: Vec<f64> = xs.iter().map(|x| x[i]).collect();
        let (m, _) = mean_var(&col);
        means[i] = m;
    }
    let mut s_first = vec![0.0; dim];
    for i in 0..dim {
        // f_{-i}: yalnız input i örnek ortalamasına ayarlı.
        let f_neg: Vec<f64> = xs
            .iter()
            .map(|x| {
                let mut x2 = x.clone();
                x2[i] = means[i];
                f(&x2)
            })
            .collect();
        let (_, v_neg) = mean_var(&f_neg);
        let s = (v_neg / v_total).clamp(0.0, 1.0);
        s_first[i] = s;
    }
    let s_total: Vec<f64> = s_first.iter().map(|s| 1.0 - s).collect();
    Ok(SobolIndices { s_first, s_total })
}

fn quantile(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    if n == 1 {
        return sorted[0];
    }
    let pos = p * (n as f64 - 1.0);
    let lo = pos.floor() as usize;
    let hi = (pos.ceil() as usize).min(n - 1);
    if lo == hi {
        sorted[lo]
    } else {
        sorted[lo] + (sorted[hi] - sorted[lo]) * (pos - lo as f64)
    }
}

/// Değerler için %68 / %95 güven aralıkları.
///
/// %68: merkezi kuantil `[q(0.16), q(0.84)]`; %95: `[q(0.025), q(0.975)]`.
pub struct ConfidenceInterval {
    pub lower68: f64,
    pub upper68: f64,
    pub lower95: f64,
    pub upper95: f64,
}

/// `values`'in sıralanmış kuantillerine göre aralıkları üretir.
pub fn confidence_intervals(values: &[f64]) -> ConfidenceInterval {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n == 0 {
        return ConfidenceInterval {
            lower68: f64::NAN,
            upper68: f64::NAN,
            lower95: f64::NAN,
            upper95: f64::NAN,
        };
    }
    ConfidenceInterval {
        lower68: quantile(&sorted, 0.16),
        upper68: quantile(&sorted, 0.84),
        lower95: quantile(&sorted, 0.025),
        upper95: quantile(&sorted, 0.975),
    }
}
