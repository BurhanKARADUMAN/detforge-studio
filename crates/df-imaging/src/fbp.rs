//! Analytic filtered back-projection (parallel beam), 2D and 3D.
//!
//! The 2D core filters each projection in the frequency domain with a
//! user-selectable kernel (Ram-Lak, Shepp-Logan, Hann), then back-projects
//! the filtered profiles onto an `n x n` pixel grid. 3D reconstruction
//! applies the same 2D pipeline slice-by-slice to a
//! `[n_angles][n_slices][n_det]` sinogram volume.

use crate::geometry::ParallelBeamGeometry;

/// Reconstruction filter applied to the projection frequency spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterKind {
    /// Pure ramp `|f|` (exact for infinite sampling, noisy in practice).
    RamLak,
    /// Ramp apodised with a sinc window `|f| * sinc(f / f_nyq)`.
    SheppLogan,
    /// Ramp apodised with a Hann window `|f| * 0.5 * (1 + cos(pi f / f_nyq))`.
    Hann,
}

impl FilterKind {
    fn window(&self, u: f64) -> f64 {
        match self {
            FilterKind::RamLak => 1.0,
            FilterKind::SheppLogan => {
                if u.abs() < 1e-12 {
                    1.0
                } else {
                    let x = std::f64::consts::PI * u * 0.5;
                    x.sin() / x
                }
            }
            FilterKind::Hann => 0.5 * (1.0 + (std::f64::consts::PI * u).cos()),
        }
    }

    #[cfg(test)]
    fn response(&self, u: f64) -> f64 {
        u.abs() * self.window(u)
    }
}

/// Iterative radix-2 Cooley-Tukey FFT (in place). `re`/`im` must have the
/// same length, a power of two. Returns an error otherwise.
fn fft(re: &mut [f64], im: &mut [f64], invert: bool) -> Result<(), String> {
    let n = re.len();
    if n == 0 || !n.is_power_of_two() || im.len() != n {
        return Err("FFT length must be a non-zero power of two".into());
    }
    bitrev_permute(re, im);
    let mut stage_len = 2usize;
    while stage_len <= n {
        let half = stage_len / 2;
        let theta = if invert {
            2.0 * std::f64::consts::PI / stage_len as f64
        } else {
            -2.0 * std::f64::consts::PI / stage_len as f64
        };
        let w_stage_re = theta.cos();
        let w_stage_im = theta.sin();
        let mut start = 0;
        while start < n {
            let mut w_re = 1.0;
            let mut w_im = 0.0;
            for k in 0..half {
                let a = start + k;
                let b = start + k + half;
                let t_re = w_re * re[b] - w_im * im[b];
                let t_im = w_re * im[b] + w_im * re[b];
                re[b] = re[a] - t_re;
                im[b] = im[a] - t_im;
                re[a] += t_re;
                im[a] += t_im;
                let (nw_re, nw_im) = (
                    w_re * w_stage_re - w_im * w_stage_im,
                    w_re * w_stage_im + w_im * w_stage_re,
                );
                w_re = nw_re;
                w_im = nw_im;
            }
            start += stage_len;
        }
        stage_len <<= 1;
    }
    if invert {
        let inv = 1.0 / n as f64;
        for v in re.iter_mut() {
            *v *= inv;
        }
        for v in im.iter_mut() {
            *v *= inv;
        }
    }
    Ok(())
}

fn bitrev_permute(re: &mut [f64], im: &mut [f64]) {
    let n = re.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let mut rev = 0u32;
        let mut x = i as u32;
        for _ in 0..bits {
            rev = (rev << 1) | (x & 1);
            x >>= 1;
        }
        let r = rev as usize;
        if r > i {
            re.swap(i, r);
            im.swap(i, r);
        }
    }
}

/// Filter one projection profile in the frequency domain.
///
/// `profile` has `n_det` samples; the transform length is the smallest power
/// of two `>= 2 * n_det` (zero padding suppresses circular wrap-around).
/// The central `n_det` samples of the filtered profile are returned.
fn filter_profile(profile: &[f64], n_det: usize, kind: FilterKind) -> Result<Vec<f64>, String> {
    if n_det == 0 {
        return Err("detector width must be > 0".into());
    }
    if profile.len() != n_det {
        return Err("profile length does not match detector width".into());
    }
    if profile.iter().any(|v| !v.is_finite()) {
        return Err("projection contains NaN/inf".into());
    }
    let mut m = 1usize;
    while m < 2 * n_det {
        m <<= 1;
    }
    // Kak & Slaney discrete spatial Ram-Lak kernel (Ch. 3, Eq. 71):
    // h[0] = 1/4, h[±k] = -1/(pi^2 * k^2) for odd k, 0 for non-zero even k.
    // Its DFT matches |f| on [-1/2, 1/2] with exact finite-support DC conservation
    // (avoiding the ~8% DC trough produced by naive frequency-domain H(0) = 0).
    let mut h_re = vec![0.0f64; m];
    let mut h_im = vec![0.0f64; m];
    h_re[0] = 0.25;
    let inv_pi2 = 1.0 / (std::f64::consts::PI * std::f64::consts::PI);
    for k in (1..m / 2).step_by(2) {
        let val = -inv_pi2 / ((k * k) as f64);
        h_re[k] = val;
        h_re[m - k] = val;
    }
    fft(&mut h_re, &mut h_im, false)?;

    // zero-pad projection to m >= 2 * n_det; the object stays at indices [0, n_det)
    let mut re = vec![0.0f64; m];
    let mut im = vec![0.0f64; m];
    re[..n_det].copy_from_slice(profile);
    fft(&mut re, &mut im, false)?;

    let f_nyq = m as f64 / 2.0;
    for k in 0..m {
        let f = if k <= m / 2 {
            k as f64
        } else {
            k as f64 - m as f64
        };
        let u = f / f_nyq;
        let win = kind.window(u);
        // Factor 2.0 keeps scale = pi / (2 * n_angles) consistent with |u| = 2|f|.
        let h = 2.0 * h_re[k] * win;
        re[k] *= h;
        im[k] *= h;
    }
    fft(&mut re, &mut im, true)?;
    let out: Vec<f64> = re[..n_det].to_vec();
    Ok(out)
}

/// 2D parallel-beam FBP reconstruction.
///
/// `sinogram` is flat `[n_angles][n_det]`. Returns an `n x n` image
/// (row-major) where `n = n_det` (detector bins map 1:1 to pixel columns).
/// Validates shapes and NaN content; never panics.
pub fn fbp2d(
    sinogram: &[f64],
    geom: &ParallelBeamGeometry,
    kind: FilterKind,
) -> Result<Vec<f64>, String> {
    if geom.n_angles == 0 || geom.n_det == 0 {
        return Err("geometry must have at least one angle and one detector bin".into());
    }
    if geom.angles.len() != geom.n_angles || geom.angles.iter().any(|a| !a.is_finite()) {
        return Err("geometry angles are inconsistent or contain NaN".into());
    }
    if sinogram.len() != geom.n_angles * geom.n_det {
        return Err(format!(
            "sinogram length {} != {}*{}",
            sinogram.len(),
            geom.n_angles,
            geom.n_det
        ));
    }
    let n = geom.n_det;
    let mut filtered: Vec<Vec<f64>> = Vec::with_capacity(geom.n_angles);
    for m in 0..geom.n_angles {
        filtered.push(filter_profile(&sinogram[m * n..(m + 1) * n], n, kind)?);
    }
    // back-projection with the standard FBP scale pi / (2 * n_angles)
    let scale = std::f64::consts::PI / (2.0 * geom.n_angles as f64);
    let nf = n as f64;
    let mut img = vec![0.0f64; n * n];
    for (m, &theta) in geom.angles.iter().enumerate() {
        let (ct, st) = (theta.cos(), theta.sin());
        let prof = &filtered[m];
        for j in 0..n {
            let y = j as f64 + 0.5 - nf / 2.0;
            for i in 0..n {
                let x = i as f64 + 0.5 - nf / 2.0;
                let t = x * ct + y * st;
                // detector bin coordinate: bin s centred at t_s = s + 0.5 - n/2
                let q = t - (0.5 - nf / 2.0);
                let s0 = q.floor();
                if s0 < 0.0 || s0 >= n as f64 - 1.0 {
                    continue; // outside detector support
                }
                let s0 = s0 as usize;
                let frac = q - s0 as f64;
                let v = prof[s0] * (1.0 - frac) + prof[s0 + 1] * frac;
                img[j * n + i] += v;
            }
        }
    }
    for v in img.iter_mut() {
        *v *= scale;
    }
    Ok(img)
}

/// 3D parallel-beam FBP: reconstructs each transverse slice independently.
///
/// `sino_volume` is flat `[n_angles][n_slices][n_det]`; the returned volume
/// is `[n_slices][n][n]` row-major with `n = n_det`. Each slice uses the
/// same geometry/angles. Validates shapes and NaN content.
pub fn fbp3d(
    sino_volume: &[f64],
    geom: &ParallelBeamGeometry,
    n_slices: usize,
    kind: FilterKind,
) -> Result<Vec<f64>, String> {
    if geom.n_angles == 0 || geom.n_det == 0 {
        return Err("geometry must have at least one angle and one detector bin".into());
    }
    if n_slices == 0 {
        return Err("n_slices must be > 0".into());
    }
    if sino_volume.len() != geom.n_angles * n_slices * geom.n_det {
        return Err(format!(
            "sino volume length {} != {}*{}*{}",
            sino_volume.len(),
            geom.n_angles,
            n_slices,
            geom.n_det
        ));
    }
    let mut vol = vec![0.0f64; n_slices * geom.n_det * geom.n_det];
    for k in 0..n_slices {
        let mut slice_sino = Vec::with_capacity(geom.n_angles * geom.n_det);
        for m in 0..geom.n_angles {
            let base = (m * n_slices + k) * geom.n_det;
            slice_sino.extend_from_slice(&sino_volume[base..base + geom.n_det]);
        }
        let rec = fbp2d(&slice_sino, geom, kind)?;
        vol[k * geom.n_det * geom.n_det..(k + 1) * geom.n_det * geom.n_det].copy_from_slice(&rec);
    }
    Ok(vol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_roundtrip_is_identity() {
        let n = 16;
        let mut re: Vec<f64> = (0..n).map(|k| ((k * 7) % 11) as f64).collect();
        let mut im = vec![0.0f64; n];
        let orig = re.clone();
        fft(&mut re, &mut im, false).unwrap();
        fft(&mut re, &mut im, true).unwrap();
        for (a, b) in re.iter().zip(orig.iter()) {
            assert!((a - b).abs() < 1e-9);
        }
        assert!(fft(&mut [0.0; 3], &mut [0.0; 3], false).is_err());
    }

    #[test]
    fn filter_kernels_are_finite_and_symmetric() {
        for kind in [FilterKind::RamLak, FilterKind::SheppLogan, FilterKind::Hann] {
            for u in [-1.0, -0.3, 0.0, 0.3, 1.0] {
                let h = kind.response(u);
                assert!(h.is_finite());
                assert!(h >= 0.0);
                assert!((h - kind.response(-u)).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn fbp2d_rejects_bad_shapes_and_nan() {
        let geom = ParallelBeamGeometry::uniform(8, 16).unwrap();
        assert!(fbp2d(&[], &geom, FilterKind::RamLak).is_err());
        assert!(fbp2d(&[f64::NAN; 128], &geom, FilterKind::RamLak).is_err());
        assert!(fbp2d(&[0.0; 7], &geom, FilterKind::RamLak).is_err());
        let empty = ParallelBeamGeometry {
            n_angles: 0,
            n_det: 0,
            angles: vec![],
        };
        assert!(fbp2d(&[0.0; 4], &empty, FilterKind::RamLak).is_err());
    }
}
