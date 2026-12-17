//! Shepp-Logan phantom generators (2D slice and 3D stack).

/// Classic Shepp-Logan ellipse parameters:
/// (A, a, b, x0, y0, angle_deg) in image units where the head ellipse
/// has semi-axes 0.69 x 0.92 fitted to a unit disc.
const ELLIPSES: [(f64, f64, f64, f64, f64, f64); 10] = [
    (1.0, 0.69, 0.92, 0.0, 0.0, 90.0),
    (-0.8, 0.6624, 0.874, 0.0, -0.0184, 0.0),
    (-0.2, 0.11, 0.31, 0.22, 0.0, -18.0),
    (-0.2, 0.16, 0.41, -0.22, 0.0, 18.0),
    (0.1, 0.21, 0.25, 0.0, 0.35, 0.0),
    (0.1, 0.046, 0.046, 0.0, 0.1, 0.0),
    (0.1, 0.046, 0.046, 0.0, -0.1, 0.0),
    (0.1, 0.046, 0.023, -0.08, -0.605, 0.0),
    (0.1, 0.023, 0.023, 0.0, -0.605, 0.0),
    (0.1, 0.023, 0.046, 0.06, -0.605, 0.0),
];

fn ellipse_value(x: f64, y: f64, a: f64, b: f64, x0: f64, y0: f64, ang_deg: f64) -> f64 {
    let t = ang_deg.to_radians();
    let (cos_t, sin_t) = (t.cos(), t.sin());
    let dx = x - x0;
    let dy = y - y0;
    let u = (dx * cos_t + dy * sin_t) / a;
    let v = (-dx * sin_t + dy * cos_t) / b;
    if u * u + v * v <= 1.0 {
        1.0
    } else {
        0.0
    }
}

/// 2D Shepp-Logan phantom on an `n x n` grid (row-major), values in [0, 1].
///
/// Returns an empty vector for `n == 0`; never panics.
pub fn shepp_logan_2d(n: usize) -> Vec<f64> {
    if n == 0 {
        return Vec::new();
    }
    let mut img = vec![0.0f64; n * n];
    let scale = n as f64;
    for j in 0..n {
        for i in 0..n {
            // image coordinates in [-0.5, 0.5]-ish, centred
            let x = (i as f64 + 0.5) / scale - 0.5;
            let y = (j as f64 + 0.5) / scale - 0.5;
            let mut v = 0.0;
            for &(a, ea, eb, x0, y0, ang) in ELLIPSES.iter() {
                v += a * ellipse_value(x, y, ea, eb, x0, y0, ang);
            }
            img[j * n + i] = v.max(0.0);
        }
    }
    img
}

/// 3D Shepp-Logan-style stack: `n_slices` transverse slices, each an `n x n`
/// 2D phantom scaled along z by an ellipsoidal envelope. Row-major
/// `[slice][row][col]`, values in [0, 1]. Empty for `n == 0` or
/// `n_slices == 0`.
pub fn shepp_logan_3d(n: usize, n_slices: usize) -> Vec<f64> {
    if n == 0 || n_slices == 0 {
        return Vec::new();
    }
    let slice = shepp_logan_2d(n);
    let mut vol = vec![0.0f64; n_slices * n * n];
    let ns_f = n_slices as f64;
    for k in 0..n_slices {
        // z envelope: ellipsoid taper so the stack reads as a 3D head-like volume
        let z = (k as f64 + 0.5) / ns_f - 0.5; // [-0.5, 0.5]
        let taper = (1.0 - 4.0 * z * z).max(0.0);
        for idx in 0..n * n {
            vol[k * n * n + idx] = slice[idx] * taper;
        }
    }
    vol
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shepp_logan_2d_values_are_bounded_and_nonzero() {
        let n = 64;
        let img = shepp_logan_2d(n);
        assert_eq!(img.len(), n * n);
        assert!(img.iter().all(|v| (0.0..=1.000_001).contains(v)));
        let sum: f64 = img.iter().sum();
        assert!(sum > 0.0);
        // centre voxel inside the head ellipse
        let c = img[(n / 2) * n + n / 2];
        assert!(c > 0.0);
    }

    #[test]
    fn shepp_logan_2d_empty_and_single_pixel_do_not_panic() {
        assert!(shepp_logan_2d(0).is_empty());
        assert_eq!(shepp_logan_2d(1).len(), 1);
    }

    #[test]
    fn shepp_logan_3d_shape_and_envelope() {
        let (n, ns) = (32, 8);
        let vol = shepp_logan_3d(n, ns);
        assert_eq!(vol.len(), ns * n * n);
        assert!(vol.iter().all(|v| (0.0..=1.000_001).contains(v)));
        // middle slices carry more activity than the tapered ends
        let mid: f64 = vol[(ns / 2) * n * n..((ns / 2) + 1) * n * n].iter().sum();
        let end: f64 = vol[..n * n].iter().sum();
        assert!(mid > end);
        assert!(shepp_logan_3d(0, 4).is_empty());
        assert!(shepp_logan_3d(4, 0).is_empty());
    }
}
