//! Image-quality metrics: PSNR and SSIM for greyscale images.

/// Peak signal to noise ratio (dB) between two equal-length images.
///
/// Values are assumed to live in `[0, 1]` (peak = 1). Returns
/// `f64::INFINITY` when the images are identical, and an error for
/// mismatched lengths or non-finite input.
pub fn psnr(a: &[f64], b: &[f64]) -> Result<f64, String> {
    if a.len() != b.len() {
        return Err("images must have the same length".into());
    }
    if a.is_empty() {
        return Err("images must not be empty".into());
    }
    if !(a.iter().chain(b.iter()).all(|v| v.is_finite())) {
        return Err("images contain NaN/inf".into());
    }
    let mse: f64 = a
        .iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y) * (x - y))
        .sum::<f64>()
        / a.len() as f64;
    if mse <= 0.0 {
        return Ok(f64::INFINITY);
    }
    Ok(-(10.0 * mse.log10()))
}

/// Structural similarity index (SSIM) between two equal-length greyscale
/// images, computed over `win x win` uniform windows (default 8).
///
/// Values are assumed to live in `[0, 1]`. Returns an error for mismatched
/// lengths, non-finite input, or a window larger than the image.
pub fn ssim(a: &[f64], b: &[f64]) -> Result<f64, String> {
    ssim_windowed(a, b, 8)
}

/// SSIM with an explicit uniform window size.
pub fn ssim_windowed(a: &[f64], b: &[f64], win: usize) -> Result<f64, String> {
    if a.len() != b.len() {
        return Err("images must have the same length".into());
    }
    if a.is_empty() {
        return Err("images must not be empty".into());
    }
    if win == 0 {
        return Err("window size must be > 0".into());
    }
    if !(a.iter().chain(b.iter()).all(|v| v.is_finite())) {
        return Err("images contain NaN/inf".into());
    }
    let n = (a.len() as f64).sqrt() as usize;
    if n * n != a.len() || win > n {
        return Err("images must be square for SSIM and the window must fit".into());
    }
    let c1 = (0.01f64).powi(2);
    let c2 = (0.03f64).powi(2);
    let mut acc = 0.0f64;
    let mut count = 0usize;
    let w = win;
    for bj in 0..n - w + 1 {
        for bi in 0..n - w + 1 {
            let (mut sa, mut sb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            let np = (w * w) as f64;
            for dj in 0..w {
                for di in 0..w {
                    let x = a[(bj + dj) * n + (bi + di)];
                    let y = b[(bj + dj) * n + (bi + di)];
                    sa += x;
                    sb += y;
                    saa += x * x;
                    sbb += y * y;
                    sab += x * y;
                }
            }
            let mu_a = sa / np;
            let mu_b = sb / np;
            let var_a = saa / np - mu_a * mu_a;
            let var_b = sbb / np - mu_b * mu_b;
            let cov = sab / np - mu_a * mu_b;
            let num = (2.0 * mu_a * mu_b + c1) * (2.0 * cov + c2);
            let den = (mu_a * mu_a + mu_b * mu_b + c1) * (var_a + var_b + c2);
            acc += num / den;
            count += 1;
        }
    }
    Ok(acc / count as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psnr_identical_images_is_infinite_and_errors_on_bad_input() {
        let a = vec![0.5; 16];
        assert_eq!(psnr(&a, &a).unwrap(), f64::INFINITY);
        assert!(psnr(&a, &[0.5; 15]).is_err());
        assert!(psnr(&[], &[]).is_err());
        assert!(psnr(&[f64::NAN; 4], &[0.0; 4]).is_err());
    }

    #[test]
    fn psnr_matches_closed_form() {
        let a = vec![0.0; 4];
        let b = vec![0.5; 4]; // MSE = 0.25 -> PSNR = 10*log10(1/0.25)
        let p = psnr(&a, &b).unwrap();
        assert!((p - (-10.0 * 0.25f64.log10())).abs() < 1e-12);
    }

    #[test]
    fn ssim_identical_images_is_one_and_bounds_hold() {
        let a: Vec<f64> = (0..64).map(|k| (k as f64) / 63.0).collect();
        let s = ssim(&a, &a).unwrap();
        assert!((s - 1.0).abs() < 1e-9);
        assert!(ssim(&a, &[0.0; 64]).is_ok());
        assert!(ssim(&a, &[0.0; 63]).is_err());
        assert!(ssim_windowed(&a, &a, 0).is_err());
        assert!(ssim_windowed(&a, &a, 9).is_err());
    }
}
