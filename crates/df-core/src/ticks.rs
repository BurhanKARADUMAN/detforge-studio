//! Heckbert (1-2-5 x 10^n) nice axis tick generator for publication-readable plots.

#[derive(Debug, Clone, PartialEq)]
pub struct NiceScale {
    pub nice_min: f64,
    pub nice_max: f64,
    pub step: f64,
    pub ticks: Vec<f64>,
}

/// Paul Heckbert's "Nice Numbers for Graph Labels" (Graphics Gems, 1990).
/// Maps a positive number to a clean 1, 2, 5, or 10 x 10^n value.
pub fn nice_num(range: f64, round: bool) -> f64 {
    let r = range.abs().max(1e-12);
    let exp = r.log10().floor();
    let frac = r / 10.0_f64.powf(exp);
    let nice_frac = if round {
        if frac < 1.5 {
            1.0
        } else if frac < 3.0 {
            2.0
        } else if frac < 7.0 {
            5.0
        } else {
            10.0
        }
    } else if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice_frac * 10.0_f64.powf(exp)
}

/// Compute outer nice ticks spanning `[nice_min, nice_max]` covering `[min_val, max_val]`.
pub fn heckbert_nice_ticks(min_val: f64, max_val: f64, max_ticks: usize) -> NiceScale {
    let mt = max_ticks.clamp(2, 20);
    let (mut lo, mut hi) = if min_val <= max_val {
        (min_val, max_val)
    } else {
        (max_val, min_val)
    };
    if (hi - lo).abs() < 1e-12 {
        let pad = if lo.abs() > 1e-9 { lo.abs() * 0.5 } else { 1.0 };
        lo -= pad;
        hi += pad;
    }

    let step = nice_num((hi - lo) / ((mt - 1) as f64), true);
    let nice_min = (lo / step).floor() * step;
    let nice_max = (hi / step).ceil() * step;
    let eps = step * 1e-6;
    let mut ticks = Vec::new();
    let mut k = 0usize;
    loop {
        let v = nice_min + (k as f64) * step;
        if v > nice_max + eps || k > 64 {
            break;
        }
        ticks.push(if v.abs() < eps { 0.0 } else { v });
        k += 1;
    }
    NiceScale {
        nice_min,
        nice_max,
        step,
        ticks,
    }
}

/// Return strictly in-domain `1-2-5 x 10^n` ticks within `[min_val, max_val]`.
pub fn heckbert_in_domain_ticks(min_val: f64, max_val: f64, max_ticks: usize) -> (f64, Vec<f64>) {
    let scale = heckbert_nice_ticks(min_val, max_val, max_ticks);
    let (lo, hi) = if min_val <= max_val {
        (min_val, max_val)
    } else {
        (max_val, min_val)
    };
    let eps = scale.step * 1e-6;
    let inner = scale
        .ticks
        .into_iter()
        .filter(|&v| v >= lo - eps && v <= hi + eps)
        .collect();
    (scale.step, inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_ticks_close(actual: &[f64], expected: &[f64]) {
        assert_eq!(
            actual.len(),
            expected.len(),
            "tick count mismatch: actual={actual:?} vs expected={expected:?}"
        );
        for (a, e) in actual.iter().zip(expected.iter()) {
            assert!(
                (a - e).abs() < 1e-9,
                "tick mismatch: {a} vs {e} (all={actual:?})"
            );
        }
    }

    #[test]
    fn generates_expected_ticks_for_mca_energy_and_counts_ranges() {
        // Former awkward MCA X-axis [15.3, 66.2] keV -> round 10 keV steps inside domain
        let (step_e, ticks_e) = heckbert_in_domain_ticks(15.3, 66.2, 6);
        assert!((step_e - 10.0).abs() < 1e-12);
        assert_ticks_close(&ticks_e, &[20.0, 30.0, 40.0, 50.0, 60.0]);

        // Former awkward MCA Y-axis [0, 3806] counts -> round 1000 steps up to 4000
        let sc_y = heckbert_nice_ticks(0.0, 3806.0, 5);
        assert!((sc_y.step - 1000.0).abs() < 1e-12);
        assert_ticks_close(&sc_y.ticks, &[0.0, 1000.0, 2000.0, 3000.0, 4000.0]);
    }

    #[test]
    fn generates_expected_ticks_for_depth_signed_and_fractional_ranges() {
        // 300 um Si PIN depth -> 0, 50, 100, 150, 200, 250, 300
        let sc_z = heckbert_nice_ticks(0.0, 300.0, 6);
        assert!((sc_z.step - 50.0).abs() < 1e-12);
        assert_ticks_close(&sc_z.ticks, &[0.0, 50.0, 100.0, 150.0, 200.0, 250.0, 300.0]);

        // Signed TOF interval [-12.4, 18.7] ns -> step 5 ns
        let (step_t, ticks_t) = heckbert_in_domain_ticks(-12.4, 18.7, 6);
        assert!((step_t - 5.0).abs() < 1e-12);
        assert_ticks_close(&ticks_t, &[-10.0, -5.0, 0.0, 5.0, 10.0, 15.0]);

        // Small fractional interval [0.0, 0.87] -> step 0.2
        let sc_f = heckbert_nice_ticks(0.0, 0.87, 5);
        assert!((sc_f.step - 0.2).abs() < 1e-12);
        assert_ticks_close(&sc_f.ticks, &[0.0, 0.2, 0.4, 0.6, 0.8, 1.0]);

        // Degenerate zero-span interval stays finite & monotonic
        let sc_deg = heckbert_nice_ticks(511.0, 511.0, 5);
        assert!(sc_deg.step > 0.0 && sc_deg.ticks.len() >= 2);
    }
}
