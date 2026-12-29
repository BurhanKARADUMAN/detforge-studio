//! Gamma interaction depth for end-readout scintillator bars (TM.8).
//!
//! A gamma that enters through an end face and travels along the bar axis interacts first at
//! depth `d` (measured from the entry face) with the truncated exponential density
//! `μ exp(-μ d) / (1 - exp(-μ L))` on `0 <= d <= L`. `μ` is the total linear attenuation
//! coefficient (NIST XCOM, `validation/tm8/xcom_lyso.json`). The gamma flight time `d / c` is
//! added to the optical times of the same event, so gamma and optical transit are one joint draw.

/// Speed of light [mm/ns].
pub const C_MM_PER_NS: f64 = 299.792458;

/// Inverse-CDF sample of the depth [mm] from a uniform `u` in [0, 1).
/// `mu_per_mm >= 0` (0 = uniform in depth), `length_mm > 0`.
pub fn sample_depth_mm(u: f64, mu_per_mm: f64, length_mm: f64) -> f64 {
    let x = mu_per_mm * length_mm;
    if x < 1e-9 {
        return u * length_mm; // uniform limit
    }
    // 1 - exp(-x) without cancellation for small x
    let one_minus = -(-x).exp_m1();
    -(-(u * one_minus)).ln_1p() / mu_per_mm
}

/// Mean depth [mm] of the truncated exponential (closed form).
pub fn mean_depth_mm(mu_per_mm: f64, length_mm: f64) -> f64 {
    let x = mu_per_mm * length_mm;
    if x < 1e-6 {
        // series: L/2 - x L/12 + ...
        return length_mm * (0.5 - x / 12.0);
    }
    1.0 / mu_per_mm - length_mm / x.exp_m1()
}

/// Probability that the gamma interacts inside the bar: `1 - exp(-μ L)`.
pub fn interaction_probability(mu_per_mm: f64, length_mm: f64) -> f64 {
    -(-mu_per_mm * length_mm).exp_m1()
}

/// Depth-slice index of depth `d` for `n` equal slices over `[0, length]`.
pub fn depth_slice(d_mm: f64, length_mm: f64, n: usize) -> usize {
    (((d_mm / length_mm) * n as f64) as usize).min(n.saturating_sub(1))
}

/// Gamma flight time over depth `d` [ns].
pub fn flight_ns(d_mm: f64) -> f64 {
    d_mm / C_MM_PER_NS
}

#[cfg(test)]
mod tests {
    use super::*;
    use df_core::Rng;

    #[test]
    fn sample_mean_matches_closed_form_and_stays_in_range() {
        for (mu, l) in [(0.0819, 3.0), (0.0819, 19.0), (0.5, 19.0), (0.001, 3.0)] {
            let mut rng = Rng::new(7);
            let n = 400_000;
            let mut s = 0.0;
            for _ in 0..n {
                let d = sample_depth_mm(rng.next_f64(), mu, l);
                assert!((0.0..=l).contains(&d), "{d}");
                s += d;
            }
            let (m, want) = (s / n as f64, mean_depth_mm(mu, l));
            assert!(
                (m - want).abs() < 4.0 * l / (12f64.sqrt() * (n as f64).sqrt()),
                "{m} {want}"
            );
        }
    }

    #[test]
    fn limits_and_monotonicity() {
        assert_eq!(sample_depth_mm(0.0, 0.08, 10.0), 0.0);
        assert!((sample_depth_mm(1.0, 0.08, 10.0) - 10.0).abs() < 1e-12);
        assert!((sample_depth_mm(0.25, 0.0, 8.0) - 2.0).abs() < 1e-12);
        assert!((mean_depth_mm(0.0, 8.0) - 4.0).abs() < 1e-12);
        // continuous across the series switch
        let (a, b) = (
            mean_depth_mm(0.99e-6 / 5.0, 5.0),
            mean_depth_mm(1.01e-6 / 5.0, 5.0),
        );
        assert!((a - b).abs() < 1e-6);
        let mut prev = 0.0;
        for k in 1..100 {
            let d = sample_depth_mm(k as f64 / 100.0, 0.08, 19.0);
            assert!(d > prev);
            prev = d;
        }
        // an exponential front-loads the interactions: mean depth below L/2
        assert!(mean_depth_mm(0.0819, 19.0) < 9.5);
        assert!(
            (interaction_probability(0.0819, 19.0) - (1.0 - (-0.0819f64 * 19.0).exp())).abs()
                < 1e-15
        );
        assert_eq!(depth_slice(19.0, 19.0, 19), 18);
        assert_eq!(depth_slice(0.0, 19.0, 19), 0);
        assert!((flight_ns(299.792458) - 1.0).abs() < 1e-12);
    }
}
