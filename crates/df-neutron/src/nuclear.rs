//! Approx. nuclear data: capture reactions (^3He, ^6Li, ^10B, CLYC, EJ-309) and
//! cross-section unit conversions.
//!
//! The cross sections and Q values below are literature estimates (barns / MeV);
//! the crate's tests check the internal consistency (unit conversion, lookup and
//! probability identities), not the tabulated numbers.

/// Atomic mass numbers used by the Fermi-age formula.
pub const ATOMIC_MASS_PROTON: f64 = 1.0;
pub const ATOMIC_MASS_CARBON: f64 = 12.0;

/// A neutron-capture reaction: cross section in barns and the reaction Q value in MeV.
pub struct CaptureReaction {
    pub name: &'static str,
    pub sigma_barns: f64,
    pub q_mev: f64,
}

const CAPTURE_REACTIONS: &[CaptureReaction] = &[
    CaptureReaction {
        name: "3he",
        sigma_barns: 5333.0,
        q_mev: 0.764,
    },
    CaptureReaction {
        name: "6li",
        sigma_barns: 940.0,
        q_mev: 4.783,
    },
    CaptureReaction {
        name: "10b",
        // Thermal 10B(n,alpha)7Li cross section (~3835 b); Q=2.790 MeV (ground state, 6%)
        // / 2.310 MeV + 0.478 MeV gamma (excited 7Li*, 94%).
        sigma_barns: 3835.0,
        q_mev: 2.790,
    },
    // Effective compound-scintillator placeholders retained for API compatibility
    // (not single-isotope thermal capture reactions).
    CaptureReaction {
        name: "clyc",
        sigma_barns: 50.0,
        q_mev: 1.63,
    },
    CaptureReaction {
        name: "ej309",
        sigma_barns: 250.0,
        q_mev: 5.0,
    },
];

/// Look up a capture reaction by isotope name (case-insensitive, e.g. `"6li"`).
pub fn capture_reaction(isotope: &str) -> Option<&'static CaptureReaction> {
    let key = isotope.trim().to_ascii_lowercase();
    CAPTURE_REACTIONS.iter().find(|r| r.name == key)
}

/// Total capture cross section in cm^2 (1 barn = 1e-24 cm^2).
pub fn capture_sigma_cm2(isotope: &str) -> Option<f64> {
    capture_reaction(isotope).map(|r| r.sigma_barns * 1e-24)
}

/// Probability that a neutron, traveling `path_cm` through a target with number
/// density `n_target_cm3`, undergoes the capture reaction at least once:
/// `p = 1 - exp(-N * sigma * path)`.
pub fn capture_probability(isotope: &str, n_target_cm3: f64, path_cm: f64) -> Option<f64> {
    let sigma_cm2 = capture_sigma_cm2(isotope)?;
    let lam = n_target_cm3 * sigma_cm2 * path_cm;
    Some(1.0 - (-lam).exp())
}
