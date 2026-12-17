//! Latin Hiperküp (LHS) örnekleme.

use crate::{OptError, Result};
use df_core::Rng;

/// `n` nokta, `dim` boyutlu `[0, 1]` kutusunda LHS ile üretilir.
///
/// Standart LHS: her boyut, `[0,1]` kutusunu n eş dilime bölerek her
/// dilime tam bir değer yerleştirir (stratify) ve boyutlar arası eşleme
/// rastgele permütasyondan gelir. Eski sürüm değerleri sıralayıp satır `i`'ye
/// `i`-th order statistic koyuyordu; bu, tüm boyutları rank-eşleşmeli
/// (monoton eğri üzerinde) yapıyordu ve örnek kümesi tanım alanını
/// exploration edemiyordu (bulundu). Aynı tohum → aynı örnek.
pub fn sample_lhs(seed: u64, n: usize, dim: usize) -> Result<Vec<Vec<f64>>> {
    if n == 0 || dim == 0 {
        return Err(OptError("n and dim must be > 0".into()));
    }
    let mut rng = Rng::new(seed);
    let mut points = vec![vec![0.0; dim]; n];
    for j in 0..dim {
        // Stratify: dilim i -> [i/n, (i+1)/n) içinden tek değer.
        let mut vals: Vec<f64> = (0..n)
            .map(|i| (i as f64 + rng.next_f64()) / n as f64)
            .collect();
        // Boyutlar arası rastgele eşleme (Fisher–Yates).
        for i in (1..n).rev() {
            let k = ((rng.next_f64() * (i as f64 + 1.0)) as usize).min(i);
            vals.swap(i, k);
        }
        for i in 0..n {
            points[i][j] = vals[i];
        }
    }
    Ok(points)
}
