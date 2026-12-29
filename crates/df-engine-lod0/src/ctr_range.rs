//! Helpers for corner-scan CTR ranges (TM.7 review fixes): independent seed streams and a
//! range that is only defined when every corner produced a finite positive value.

/// Derive an independent stream seed from `seed` and a stream `tag` (SplitMix64 finaliser), so two
/// consumers of the same base seed do not share a PRNG sequence.
pub fn derive_seed(seed: u64, tag: u64) -> u64 {
    let mut z = seed
        ^ tag
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            .wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `[min, max]` over corner values; `None` unless EVERY corner is `Some(finite, > 0)`
/// (a missing, NaN, infinite or non-positive corner invalidates the whole range).
pub fn complete_range(vals: &[Option<f64>]) -> Option<(f64, f64)> {
    if vals.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for v in vals {
        let v = (*v)?;
        if !v.is_finite() || v <= 0.0 {
            return None;
        }
        lo = lo.min(v);
        hi = hi.max(v);
    }
    Some((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_seed_differs_from_base_and_tags() {
        let s = 12345u64;
        assert_ne!(derive_seed(s, 1), s);
        assert_ne!(derive_seed(s, 1), derive_seed(s, 2));
        assert_eq!(derive_seed(s, 1), derive_seed(s, 1));
    }

    #[test]
    fn range_requires_all_corners_finite() {
        assert_eq!(complete_range(&[Some(2.0), Some(5.0)]), Some((2.0, 5.0)));
        assert_eq!(complete_range(&[Some(2.0), None]), None);
        assert_eq!(complete_range(&[Some(2.0), Some(f64::NAN)]), None);
        assert_eq!(complete_range(&[Some(f64::INFINITY)]), None);
        assert_eq!(complete_range(&[Some(-1.0)]), None);
        assert_eq!(complete_range(&[]), None);
    }
}
