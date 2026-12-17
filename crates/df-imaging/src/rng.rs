//! Minimal deterministic RNG for synthetic imaging data (std-only).
//!
//! SplitMix64 state evolution with Box–Muller normals and exponential draws.
//! Not cryptographically secure; intended for reproducible test phantoms.

/// Deterministic 64-bit RNG.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
    normal_cache: Option<f64>,
}

impl Rng {
    /// Create an RNG from an integer seed.
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            normal_cache: None,
        }
    }

    /// Next uniform draw in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Next standard-normal draw scaled by `sigma` and shifted by `mu`.
    pub fn next_normal(&mut self, mu: f64, sigma: f64) -> f64 {
        if let Some(c) = self.normal_cache.take() {
            return mu + sigma * c;
        }
        loop {
            let u1 = self.next_f64();
            if u1 > 0.0 {
                let u2 = self.next_f64();
                let r = (-2.0 * u1.ln()).sqrt();
                let theta = std::f64::consts::TAU * u2;
                self.normal_cache = Some(r * theta.sin());
                return mu + sigma * r * theta.cos();
            }
        }
    }

    /// Next exponential draw with mean `beta`.
    pub fn next_exponential(&mut self, beta: f64) -> f64 {
        -beta * (1.0 - self.next_f64()).max(1e-300).ln()
    }

    /// Next raw 64-bit word (splitmix64 step).
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}
