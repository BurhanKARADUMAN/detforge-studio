//! Photopeak location in a binned spectrum (shared by the built-in analysis and the
//! spectroscopy ROI default).

/// FWHM = 2 √(2 ln 2) σ.
pub const FWHM_FACTOR: f64 = 2.354_820_045_030_949_3;

/// Highest-energy local maximum of the 3-bin smoothed spectrum that reaches `min_fraction`
/// of the tallest smoothed bin. Returns (centre, FWHM) on the `x` axis; the FWHM comes from
/// the half-maximum crossings and is at least one bin wide.
pub fn find_photopeak(x: &[f64], y: &[f64], min_fraction: f64) -> Option<(f64, f64)> {
    let n = y.len();
    if n < 5 || x.len() != n {
        return None;
    }
    let ys: Vec<f64> = (0..n)
        .map(|i| {
            let lo = i.saturating_sub(1);
            let hi = (i + 1).min(n - 1);
            y[lo..=hi].iter().map(|v| v.max(0.0)).sum::<f64>() / 3.0
        })
        .collect();
    let floor = min_fraction * ys.iter().cloned().fold(0.0, f64::max);
    let i = (1..n - 1)
        .filter(|&i| ys[i] >= ys[i - 1] && ys[i] >= ys[i + 1] && ys[i] >= floor && ys[i] > 0.0)
        .max()?;
    let half = ys[i] / 2.0;
    let mut lo = i;
    while lo > 0 && ys[lo] > half {
        lo -= 1;
    }
    let mut hi = i;
    while hi < n - 1 && ys[hi] > half {
        hi += 1;
    }
    let bin_w = (x[1] - x[0]).abs();
    Some((x[i], (x[hi] - x[lo]).abs().max(bin_w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_highest_energy_peak_and_its_width() {
        let x: Vec<f64> = (0..200).map(|i| i as f64 * 5.0).collect();
        // Compton-like shoulder, a tall low-energy peak and the photopeak at 662 (σ = 20)
        let y: Vec<f64> = x
            .iter()
            .map(|&v| {
                let g = |m: f64, s: f64, a: f64| a * (-0.5 * ((v - m) / s).powi(2)).exp();
                g(80.0, 10.0, 900.0) + g(662.0, 20.0, 400.0) + if v < 480.0 { 60.0 } else { 0.0 }
            })
            .collect();
        let (c, fwhm) = find_photopeak(&x, &y, 0.2).unwrap();
        assert!((c - 662.0).abs() <= 5.0, "{c}");
        assert!((fwhm - FWHM_FACTOR * 20.0).abs() < 12.0, "{fwhm}");
        assert!(find_photopeak(&x, &vec![0.0; 200], 0.2).is_none());
    }
}
