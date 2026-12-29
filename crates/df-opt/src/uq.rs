//! Monte Carlo UQ / Sobol küresel duyarlılık.
//!
//! - [`sample_inputs`]: MC / LHS / düşük-discrepancy (`Sobol`: asal tabanlı
//!   karıştırılmış genelleştirilmiş van der Corput / Halton dizisi) örnekleme
//!   (girdi kutusunda `(0, 1)`).
//! - [`sample_correlated`]: Gauss kopula tabanlı korelasyonlu girdi örnekleme
//!   (`z_i = sqrt(rho)*g + sqrt(1-rho)*e_i`, `g, e_i ~ N(0, 1)`, `u_i = Phi(z_i)`).
//!   Marjinal `Uniform(0, 1)` dağılımını korur; clamp veya min-max yeniden
//!   ölçekleme yapmaz ve `0.0` / `1.0` uçlarını üretmez.
//! - [`sobol_indices_saltelli`]: iki bağımsız örnek matrisi `A` ve `B`
//!   (`A_B^(i)` ve `B_A^(i)` melez matrisleri) ile simetrikleştirilmiş
//!   Saltelli (2010, Denk. b) birinci derece (`S_1`) ve Jansen (1999 /
//!   Saltelli 2010, Denk. f) toplam etki (`S_T`) Sobol duyarlılık indeksleri.
//!   **Sınır:** Korelasyonlu girdilerde (`rho > 0`) bağımsız yeniden örnekleme
//!   korelasyonu kırdığından indeksler yalnızca bağımsız girdi yaklaşımıdır.
//! - [`mean_fix_ratio`] (ve geriye dönük uyumlu [`sobol_indices`]): kullanımdan
//!   kalkacak (deprecated) tek-matrisli ortalama-sabitleme (frozen-mean) artık
//!   varyans oranı kestirimi (`residual_var_ratio[i] = Var(f_{-i}) / V`,
//!   `complement_ratio[i] = 1 - residual_var_ratio[i]`); genel doğrusal olmayan
//!   veya etkileşimli modellerde gerçek Sobol `S_1` / `S_T` indeksleri değildir
//!   — yeni kod [`sobol_indices_saltelli`] kullanmalıdır.
//! - [`confidence_intervals`]: %68 / %95 güven aralıkları
//!   (merkezi ampirik kuantiller: q(0.16)/q(0.84) ve q(0.025)/q(0.975)).

use crate::acquisition::norm_cdf;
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
    /// Düşük-discrepancy dizisi (boyut başına asal tabanlı deterministik
    /// karıştırılmış genelleştirilmiş van der Corput / Halton radical inverse;
    /// taban-2 dengesi için `N`'in ikinin kuvveti olması önerilir).
    Sobol,
}

fn validate(n: usize, dim: usize) -> Result<()> {
    if n == 0 || dim == 0 {
        return Err(OptError("n and dim must be > 0".into()));
    }
    Ok(())
}

/// `n` nokta, `dim` boyutlu `(0, 1)` kutusunda verilen yöntemle üretilir.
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

/// Deterministik SplitMix64 karıştırıcı (boyut başına asal-modüler basamak çarpanı için).
fn mix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Deterministik doğrusal basamak karıştırmalı van der Corput radical inverse:
/// `r' = (digit_b(t) * mult) mod base`, `v(t) = Σ r' · base^{-(b+1)}`.
///
/// Asal `base` ve `1 <= mult < base` için `r -> r'` sıfırı sabit tutan bir
/// bijeksiyondur; 1B eş-dağılımı tam korur ve yüksek asal tabanlar arasındaki
/// köşegen korelasyonunu giderir. `t >= 1` için kesin olarak `(0, 1)` içindedir.
fn radical_inverse_scrambled(mut t: u64, base: u64, mult: u64) -> f64 {
    let mut v = 0.0;
    let mut f = 1.0;
    while t > 0 {
        let r = (t % base).wrapping_mul(mult) % base;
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

/// Asal tabanlı karıştırılmış genelleştirilmiş van der Corput (Halton)
/// düşük-discrepancy dizisi: boyut 0 standart taban-2 van der Corput (`mult=1`),
/// yüksek boyutlar `(j+1).` asal tabanında deterministik aralarında asal
/// `mult in [1, base - 1]` basamak permütasyonu kullanır.
fn sobol_sequence(n: usize, dim: usize) -> Vec<Vec<f64>> {
    let bases = prime_bases(dim);
    let mults: Vec<u64> = bases
        .iter()
        .enumerate()
        .map(|(j, &base)| {
            if base <= 2 {
                1
            } else {
                1 + (mix64(j as u64 + 1) % (base - 1))
            }
        })
        .collect();
    (1u64..=n as u64)
        .map(|k| {
            (0..dim)
                .map(|j| radical_inverse_scrambled(k, bases[j], mults[j]))
                .collect()
        })
        .collect()
}

/// Gauss kopula ile korelasyonlu girdi örnekleme (`rho in [0, 1)`).
///
/// Her örnek `k` için standart normal ortak faktör `g_k ~ N(0, 1)` ve
/// bağımsız `e_{k,i} ~ N(0, 1)` üretilir:
/// - `z_{k,i} = sqrt(rho) * g_k + sqrt(1 - rho) * e_{k,i} ~ N(0, 1)`
///   (`Corr(z_i, z_j) = rho`, `Var(z_i) = 1`),
/// - `u_{k,i} = Phi(z_{k,i}) ~ Uniform(0, 1)`.
///
/// Marjinal dağılım bozulmaz (clamp ve min-max yeniden ölçekleme yapılmaz);
/// kayan nokta taşmasına karşı `(0, 1)` açık aralığı korunarak `0.0` ve `1.0`
/// uçlarının (`Phi^-1(0)`, `Phi^-1(1)`) oluşması engellenir.
pub fn sample_correlated(seed: u64, n: usize, dim: usize, rho: f64) -> Result<Vec<Vec<f64>>> {
    validate(n, dim)?;
    if !rho.is_finite() || !(0.0..1.0).contains(&rho) {
        return Err(OptError("rho must be in [0, 1)".into()));
    }
    let sqrt_rho = rho.sqrt();
    let sqrt_one_minus_rho = (1.0 - rho).sqrt();
    let mut rng = Rng::new(seed);
    let mut out = vec![vec![0.0; dim]; n];
    for row in out.iter_mut() {
        let g = rng.next_normal(0.0, 1.0);
        for val in row.iter_mut() {
            let e = rng.next_normal(0.0, 1.0);
            let z = sqrt_rho * g + sqrt_one_minus_rho * e;
            // Standart normal CDF: (0, 1) açık aralığı korunur, Phi^-1(0)/Phi^-1(1) oluşmaz.
            let u = norm_cdf(z);
            *val = u.clamp(1e-15, 1.0 - 1e-15);
        }
    }
    Ok(out)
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

/// Duyarlılık indeksleri (`S_1` birinci derece, `S_T` toplam etki).
///
/// - [`sobol_indices_saltelli`] gerçek varyans tabanlı Sobol indekslerini
///   (`S_1` Saltelli 2010 Denk. b, `S_T` Jansen 1999 Denk. f) üretir.
/// - [`sobol_indices`] geriye dönük uyumluluk için eski tek-matrisli
///   ortalama-sabitleme oranlarını (`Var(f_{-i}) / V` ve `1 - Var(f_{-i}) / V`)
///   döndürür.
#[derive(Debug, Clone, PartialEq)]
pub struct SobolIndices {
    /// Birinci derece duyarlılık indeksleri `S_1i` (input başına).
    pub s_first: Vec<f64>,
    /// Toplam etki duyarlılık indeksleri `S_Ti` (input başına).
    pub s_total: Vec<f64>,
}

/// İki bağımsız örnek matrisi `a` ve `b` (`n x dim`) üzerinden gerçek varyans
/// tabanlı Sobol birinci derece (`S_1`) ve toplam etki (`S_T`) indekslerini
/// simetrikleştirilmiş Saltelli (2010, Denk. b) ve Jansen (1999, Denk. f)
/// tahmincileriyle hesaplar.
///
/// Her girdi `i` için `AB^(i)` (`a`'nın `i.` sütunu `b`'den) ve `BA^(i)`
/// (`b`'nin `i.` sütunu `a`'dan) matrisleri değerlendirilir; ortak ortalama
/// `mu` ve ortak varyans `V` (`y_a` ve `y_b` üzerinde `2n` örnek) kullanılır:
/// - `S_1i = (1 / (2n V)) * Σ_k [(y_b[k] - mu)(y_ab_i[k] - y_a[k]) + (y_a[k] - mu)(y_ba_i[k] - y_b[k])]`
/// - `S_Ti = (1 / (4n V)) * Σ_k [(y_a[k] - y_ab_i[k])^2 + (y_b[k] - y_ba_i[k])^2]`
///
/// `dim == 1` ve `V > 0` için her iki indeks analitik olarak `1.0` döner.
/// Korelasyonlu girdilerde (`rho > 0`) sütun değişimi girdi korelasyonunu
/// kırdığından sonuçlar yalnızca bağımsız girdi yaklaşımı olarak yorumlanmalıdır.
pub fn sobol_indices_saltelli<F>(
    f: F,
    a: &[Vec<f64>],
    b: &[Vec<f64>],
) -> Result<SobolIndices, OptError>
where
    F: Fn(&[f64]) -> f64,
{
    if a.is_empty() || b.is_empty() {
        return Err(OptError("at least one sample is required".into()));
    }
    if a.len() != b.len() {
        return Err(OptError(format!(
            "matrices a and b must have the same number of rows: {} vs {}",
            a.len(),
            b.len()
        )));
    }
    let dim = a[0].len();
    if dim == 0 {
        return Err(OptError("input vector must not be empty".into()));
    }
    for (row_a, row_b) in a.iter().zip(b.iter()) {
        if row_a.len() != dim || row_b.len() != dim {
            return Err(OptError(format!(
                "input vectors must have the same length: expected {dim}"
            )));
        }
    }
    let y_a: Vec<f64> = a.iter().map(|x| f(x)).collect();
    sobol_indices_saltelli_with_ya(f, a, b, &y_a)
}

/// Önceden değerlendirilmiş `y_a = f(a)` kullanarak Saltelli/Jansen Sobol
/// indekslerini hesaplar (`budget.rs` içindeki çift model çağrısını önler).
pub(crate) fn sobol_indices_saltelli_with_ya<F>(
    f: F,
    a: &[Vec<f64>],
    b: &[Vec<f64>],
    y_a: &[f64],
) -> Result<SobolIndices, OptError>
where
    F: Fn(&[f64]) -> f64,
{
    if a.is_empty() || b.is_empty() {
        return Err(OptError("at least one sample is required".into()));
    }
    if a.len() != b.len() || a.len() != y_a.len() {
        return Err(OptError(format!(
            "sample counts must match: a={}, b={}, y_a={}",
            a.len(),
            b.len(),
            y_a.len()
        )));
    }
    let dim = a[0].len();
    if dim == 0 {
        return Err(OptError("input vector must not be empty".into()));
    }
    for (row_a, row_b) in a.iter().zip(b.iter()) {
        if row_a.len() != dim || row_b.len() != dim {
            return Err(OptError(format!(
                "input vectors must have the same length: expected {dim}"
            )));
        }
    }
    if y_a.iter().any(|y| !y.is_finite()) {
        return Err(OptError(
            "model returned non-finite value during Sobol evaluation".into(),
        ));
    }
    let y_b: Vec<f64> = b.iter().map(|x| f(x)).collect();
    if y_b.iter().any(|y| !y.is_finite()) {
        return Err(OptError(
            "model returned non-finite value during Sobol evaluation".into(),
        ));
    }

    let n = a.len();
    let two_n = (2 * n) as f64;
    let mu = (y_a.iter().sum::<f64>() + y_b.iter().sum::<f64>()) / two_n;
    let v_total = (y_a.iter().map(|&y| (y - mu) * (y - mu)).sum::<f64>()
        + y_b.iter().map(|&y| (y - mu) * (y - mu)).sum::<f64>())
        / two_n;

    if v_total <= 0.0 || !v_total.is_finite() {
        return Ok(SobolIndices {
            s_first: vec![0.0; dim],
            s_total: vec![0.0; dim],
        });
    }

    // Tek değişkenli (dim == 1) sabit olmayan herhangi bir modelde S_1 = S_T = 1 kesindir.
    if dim == 1 {
        return Ok(SobolIndices {
            s_first: vec![1.0],
            s_total: vec![1.0],
        });
    }

    let mut s_first = vec![0.0; dim];
    let mut s_total = vec![0.0; dim];
    let mut pt_ab = vec![0.0; dim];
    let mut pt_ba = vec![0.0; dim];

    for i in 0..dim {
        let mut sum_s1 = 0.0;
        let mut sum_st = 0.0;
        for k in 0..n {
            pt_ab.copy_from_slice(&a[k]);
            pt_ab[i] = b[k][i];
            let y_ab = f(&pt_ab);

            pt_ba.copy_from_slice(&b[k]);
            pt_ba[i] = a[k][i];
            let y_ba = f(&pt_ba);

            if !y_ab.is_finite() || !y_ba.is_finite() {
                return Err(OptError(
                    "model returned non-finite value during Sobol evaluation".into(),
                ));
            }

            let d_ab = y_ab - y_a[k];
            let d_ba = y_ba - y_b[k];
            sum_s1 += (y_b[k] - mu) * d_ab + (y_a[k] - mu) * d_ba;
            sum_st += d_ab * d_ab + d_ba * d_ba;
        }
        s_first[i] = (sum_s1 / (2.0 * n as f64 * v_total)).clamp(0.0, 1.0);
        s_total[i] = (sum_st / (4.0 * n as f64 * v_total)).clamp(0.0, 1.0);
    }

    Ok(SobolIndices { s_first, s_total })
}

/// Eski tek-matrisli ortalama-sabitleme (frozen-mean) artık varyans oranları.
///
/// **Kullanımdan kalkacak (deprecated):** Gerçek varyans tabanlı Sobol indeksleri
/// değildir; girdi `i` örnek ortalamasına sabitlendiğinde kalan varyans oranını
/// (`residual_var_ratio[i] = Var(f_{-i}) / V`) ve tümleyenini
/// (`complement_ratio[i] = 1 - residual_var_ratio[i]`) tutar. Gerçek Sobol
/// `S_1` ve `S_T` indeksleri için [`sobol_indices_saltelli`] kullanın.
#[derive(Debug, Clone, PartialEq)]
pub struct MeanFixRatio {
    /// Girdi `i` örnek ortalamasına sabitlendiğinde kalan varyans oranı `Var(f_{-i}) / V`.
    pub residual_var_ratio: Vec<f64>,
    /// Tümleyen oran `1 - residual_var_ratio[i]`.
    pub complement_ratio: Vec<f64>,
}

/// Eski tek-matrisli ortalama-sabitleme (frozen-mean) artık varyans oranı kestirimi.
///
/// **Kullanımdan kalkacak (deprecated):** Girdi `i` örnek ortalamasına sabitlenerek
/// `residual_var_ratio[i] = Var(f_{-i}) / V` ve `complement_ratio[i] = 1 - residual_var_ratio[i]`
/// hesaplar. Gerçek birinci derece Sobol indeksi `S_1i` veya toplam etki `S_Ti`
/// değildir (`complement_ratio[i]` yalnızca `f(X_{~i}, E[X_i]) = E[f | X_{~i}]`
/// sağlandığında `S_Ti` ile çakışır). Gerçek Sobol `S_1` ve `S_T` için
/// [`sobol_indices_saltelli`] kullanın.
pub fn mean_fix_ratio<F>(f: F, xs: &[Vec<f64>]) -> Result<MeanFixRatio, OptError>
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
    if v_total <= 0.0 || !v_total.is_finite() {
        // Sabit fonksiyon: tüm oranlar sıfır.
        return Ok(MeanFixRatio {
            residual_var_ratio: vec![0.0; dim],
            complement_ratio: vec![0.0; dim],
        });
    }
    // Her input için örnek ortalaması.
    let mut means = vec![0.0; dim];
    for i in 0..dim {
        let col: Vec<f64> = xs.iter().map(|x| x[i]).collect();
        let (m, _) = mean_var(&col);
        means[i] = m;
    }
    let mut residual_var_ratio = vec![0.0; dim];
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
        residual_var_ratio[i] = (v_neg / v_total).clamp(0.0, 1.0);
    }
    let complement_ratio: Vec<f64> = residual_var_ratio.iter().map(|r| 1.0 - r).collect();
    Ok(MeanFixRatio {
        residual_var_ratio,
        complement_ratio,
    })
}

/// Eski tek-matrisli ortalama-sabitleme (frozen-mean) artık varyans oranı kestirimi
/// ([`mean_fix_ratio`] için geriye dönük uyumluluk sarmalayıcısı; kullanımdan kalkacak).
///
/// Girdi `i` örnek ortalamasına sabitlenerek `s_first[i] = Var(f_{-i}) / V` ve
/// `s_total[i] = 1 - s_first[i]` hesaplar. **Dikkat:** `s_first[i]` gerçek
/// birinci derece Sobol indeksi `S_1i` değil, girdi `i` sabitlendiğinde kalan
/// varyans oranıdır; `s_total[i]` ise yalnızca `f(X_{~i}, E[X_i]) = E[f | X_{~i}]`
/// sağlandığında gerçek `S_Ti` ile çakışır. Gerçek Sobol `S_1` ve `S_T` için
/// [`sobol_indices_saltelli`] kullanın.
pub fn sobol_indices<F>(f: F, xs: &[Vec<f64>]) -> Result<SobolIndices, OptError>
where
    F: Fn(&[f64]) -> f64,
{
    let r = mean_fix_ratio(f, xs)?;
    Ok(SobolIndices {
        s_first: r.residual_var_ratio,
        s_total: r.complement_ratio,
    })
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
#[derive(Debug, Clone, Copy, PartialEq)]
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

pub use crate::budget::{
    closed_form_linear_budget, compute_uncertainty_budget, norm_inv_cdf, ClosedFormLinearBudget,
    InputDistribution, InputParameter, ObservableKind, ParameterContribution,
    StatisticalContribution, StatisticalUncertainty, UncertaintyBudget, UncertaintyBudgetConfig,
    UncertaintySource,
};
